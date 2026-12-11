package com.asc.server;

import android.os.SystemClock;
import android.view.InputDevice;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.MotionEvent;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.EOFException;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;

public final class ControlHandler implements Runnable {
    private static final int MSG_INJECT_KEYCODE = 0;
    private static final int MSG_INJECT_TEXT = 1;
    private static final int MSG_INJECT_TOUCH = 2;
    private static final int MSG_INJECT_SCROLL = 3;
    private static final int MSG_BACK_OR_SCREEN_ON = 4;
    private static final int MSG_GET_CLIPBOARD = 7;
    private static final int MSG_SET_CLIPBOARD = 8;
    private static final int MSG_SET_DISPLAY_POWER = 9;
    private static final int MSG_UHID_CREATE = 12;
    private static final int MSG_UHID_INPUT = 13;
    private static final int MSG_UHID_DESTROY = 14;

    private static final int DEVICE_MSG_CLIPBOARD = 0;
    private static final int DEVICE_MSG_ACK_CLIPBOARD = 1;
    private static final int DEVICE_MSG_UHID_OUTPUT = 2;

    private final DataInputStream in;
    private final DataOutputStream out;
    private KeyCharacterMap kcm;
    private final UhidManager uhid = new UhidManager(this);
    private volatile boolean running = true;
    private volatile String lastClipboardText = "";
    private long touchDownTime = 0;

    public ControlHandler(InputStream in, OutputStream out) {
        this.in = new DataInputStream(in);
        this.out = new DataOutputStream(out);
        try {
            this.kcm = KeyCharacterMap.load(KeyCharacterMap.VIRTUAL_KEYBOARD);
        } catch (Throwable e) {
            System.err.println("[asc-server] KeyCharacterMap.load failed: " + e);
        }
        String initial = AndroidApis.getClipboardText();
        if (initial != null) {
            this.lastClipboardText = initial;
        }
        Thread clipThread = new Thread(this::clipboardPollLoop, "asc-clipboard");
        clipThread.setDaemon(true);
        clipThread.start();
    }

    private void clipboardPollLoop() {
        while (running) {
            try {
                Thread.sleep(600);
                if (!running) break;
                String current = AndroidApis.getClipboardText();
                if (current != null && !current.isEmpty() && !current.equals(lastClipboardText)) {
                    lastClipboardText = current;
                    sendClipboard(current);
                }
            } catch (Throwable ignored) {
            }
        }
    }

    public void stop() {
        running = false;
        uhid.closeAll();
    }

    @Override
    public void run() {
        try {
            while (running) {
                int type = in.readUnsignedByte();
                switch (type) {
                    case MSG_INJECT_KEYCODE: {
                        int action = in.readUnsignedByte();
                        int keycode = in.readInt();
                        int repeat = in.readInt();
                        int metastate = in.readInt();
                        long now = SystemClock.uptimeMillis();
                        KeyEvent ev = new KeyEvent(now, now, action, keycode, repeat, metastate,
                                KeyCharacterMap.VIRTUAL_KEYBOARD, 0, 0, InputDevice.SOURCE_KEYBOARD);
                        AndroidApis.injectInputEvent(ev, 0);
                        break;
                    }
                    case MSG_INJECT_TEXT: {
                        int len = in.readInt();
                        byte[] buf = new byte[len];
                        in.readFully(buf);
                        String text = new String(buf, StandardCharsets.UTF_8);
                        if (kcm != null) {
                            KeyEvent[] events = kcm.getEvents(text.toCharArray());
                            if (events != null) {
                                for (KeyEvent ev : events) {
                                    AndroidApis.injectInputEvent(ev, 0);
                                }
                            }
                        }
                        break;
                    }
                    case MSG_INJECT_TOUCH: {
                        int action = in.readUnsignedByte();
                        long pointerId = in.readLong();
                        int x = in.readInt();
                        int y = in.readInt();
                        int screenW = in.readUnsignedShort();
                        int screenH = in.readUnsignedShort();
                        int pressureU16 = in.readUnsignedShort();
                        int actionButton = in.readInt();
                        int buttons = in.readInt();
                        injectTouch(action, pointerId, x, y, screenW, screenH, pressureU16 / 65535f, actionButton, buttons);
                        break;
                    }
                    case MSG_INJECT_SCROLL: {
                        int x = in.readInt();
                        int y = in.readInt();
                        int screenW = in.readUnsignedShort();
                        int screenH = in.readUnsignedShort();
                        int hscroll = in.readShort();
                        int vscroll = in.readShort();
                        int buttons = in.readInt();
                        injectScroll(x, y, screenW, screenH, hscroll / 2048f, vscroll / 2048f, buttons);
                        break;
                    }
                    case MSG_BACK_OR_SCREEN_ON: {
                        int action = in.readUnsignedByte();
                        int keycode = AndroidApis.isScreenOn() ? KeyEvent.KEYCODE_BACK : KeyEvent.KEYCODE_POWER;
                        long now = SystemClock.uptimeMillis();
                        KeyEvent ev = new KeyEvent(now, now, action, keycode, 0, 0,
                                KeyCharacterMap.VIRTUAL_KEYBOARD, 0, 0, InputDevice.SOURCE_KEYBOARD);
                        AndroidApis.injectInputEvent(ev, 0);
                        break;
                    }
                    case MSG_GET_CLIPBOARD: {
                        in.readUnsignedByte();
                        String clip = AndroidApis.getClipboardText();
                        if (clip != null) {
                            sendClipboard(clip);
                        }
                        break;
                    }
                    case MSG_SET_CLIPBOARD: {
                        long seq = in.readLong();
                        boolean paste = in.readUnsignedByte() != 0;
                        int len = in.readInt();
                        byte[] buf = new byte[len];
                        in.readFully(buf);
                        String text = new String(buf, StandardCharsets.UTF_8);
                        lastClipboardText = text;
                        AndroidApis.setClipboardText(text);
                        if (paste) {
                            long now = SystemClock.uptimeMillis();
                            AndroidApis.injectInputEvent(new KeyEvent(now, now, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_PASTE, 0), 0);
                            AndroidApis.injectInputEvent(new KeyEvent(now, now, KeyEvent.ACTION_UP, KeyEvent.KEYCODE_PASTE, 0), 0);
                        }
                        sendAckClipboard(seq);
                        break;
                    }
                    case MSG_SET_DISPLAY_POWER: {
                        int on = in.readUnsignedByte();
                        AndroidApis.setDisplayPowerMode(on == 0 ? 0 : 2);
                        break;
                    }
                    case MSG_UHID_CREATE: {
                        int id = in.readUnsignedShort();
                        int vendor = in.readUnsignedShort();
                        int product = in.readUnsignedShort();
                        int nameLen = in.readUnsignedByte();
                        byte[] nameBuf = new byte[nameLen];
                        in.readFully(nameBuf);
                        int descLen = in.readUnsignedShort();
                        byte[] descBuf = new byte[descLen];
                        in.readFully(descBuf);
                        uhid.create(id, vendor, product, new String(nameBuf, StandardCharsets.UTF_8), descBuf);
                        break;
                    }
                    case MSG_UHID_INPUT: {
                        int id = in.readUnsignedShort();
                        int len = in.readUnsignedShort();
                        byte[] data = new byte[len];
                        in.readFully(data);
                        uhid.input(id, data);
                        break;
                    }
                    case MSG_UHID_DESTROY: {
                        int id = in.readUnsignedShort();
                        uhid.destroy(id);
                        break;
                    }
                    default:
                        System.err.println("[asc-server] Unknown control opcode: " + type);
                        return;
                }
            }
        } catch (EOFException e) {
        } catch (IOException e) {
        } catch (Throwable e) {
            System.err.println("[asc-server] ControlHandler error: " + e);
        } finally {
            uhid.closeAll();
        }
    }

    private static final class PointerState {
        final int localId;
        float x;
        float y;
        float pressure;

        PointerState(int localId, float x, float y, float pressure) {
            this.localId = localId;
            this.x = x;
            this.y = y;
            this.pressure = pressure;
        }
    }

    private final java.util.LinkedHashMap<Long, PointerState> activePointers = new java.util.LinkedHashMap<>();

    private float[] scaleToDisplay(int x, int y, int screenW, int screenH) {
        int[] phys = AndroidApis.getDisplaySize(0);
        float sx = (screenW > 0 && phys[0] > 0) ? (x * (float) phys[0] / (float) screenW) : x;
        float sy = (screenH > 0 && phys[1] > 0) ? (y * (float) phys[1] / (float) screenH) : y;
        return new float[]{sx, sy};
    }

    private int allocateLocalPointerId() {
        for (int candidate = 0; candidate < 10; candidate++) {
            boolean used = false;
            for (PointerState ps : activePointers.values()) {
                if (ps.localId == candidate) {
                    used = true;
                    break;
                }
            }
            if (!used) return candidate;
        }
        return activePointers.size();
    }

    private void injectTouch(int action, long pointerId, int x, int y, int screenW, int screenH, float pressure, int actionButton, int buttons) {
        long now = SystemClock.uptimeMillis();
        float[] scaled = scaleToDisplay(x, y, screenW, screenH);
        float sx = scaled[0];
        float sy = scaled[1];

        PointerState state = activePointers.get(pointerId);
        if (action == MotionEvent.ACTION_DOWN) {
            if (activePointers.isEmpty()) {
                touchDownTime = now;
            }
            if (state == null) {
                state = new PointerState(allocateLocalPointerId(), sx, sy, pressure);
                activePointers.put(pointerId, state);
            } else {
                state.x = sx;
                state.y = sy;
                state.pressure = pressure;
            }
        } else if (state != null) {
            state.x = sx;
            state.y = sy;
            state.pressure = pressure;
        } else {
            state = new PointerState(allocateLocalPointerId(), sx, sy, pressure);
            activePointers.put(pointerId, state);
        }

        int count = activePointers.size();
        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[count];
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[count];
        int idx = 0;
        int targetIndex = 0;
        for (java.util.Map.Entry<Long, PointerState> entry : activePointers.entrySet()) {
            PointerState ps = entry.getValue();
            if (entry.getKey() == pointerId) {
                targetIndex = idx;
            }
            props[idx] = new MotionEvent.PointerProperties();
            props[idx].id = ps.localId;
            props[idx].toolType = MotionEvent.TOOL_TYPE_FINGER;

            coords[idx] = new MotionEvent.PointerCoords();
            coords[idx].x = ps.x;
            coords[idx].y = ps.y;
            coords[idx].pressure = ps.pressure;
            coords[idx].size = 1f;
            idx++;
        }

        int motionAction = action;
        if (count > 1) {
            if (action == MotionEvent.ACTION_DOWN) {
                motionAction = MotionEvent.ACTION_POINTER_DOWN | (targetIndex << MotionEvent.ACTION_POINTER_INDEX_SHIFT);
            } else if (action == MotionEvent.ACTION_UP) {
                motionAction = MotionEvent.ACTION_POINTER_UP | (targetIndex << MotionEvent.ACTION_POINTER_INDEX_SHIFT);
            }
        }

        MotionEvent ev = MotionEvent.obtain(
                touchDownTime, now, motionAction, count, props, coords,
                0, buttons, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0
        );
        AndroidApis.injectInputEvent(ev, 0);
        ev.recycle();

        if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
            activePointers.remove(pointerId);
        }
    }

    private void injectScroll(int x, int y, int screenW, int screenH, float hscroll, float vscroll, int buttons) {
        long now = SystemClock.uptimeMillis();
        float[] scaled = scaleToDisplay(x, y, screenW, screenH);
        MotionEvent.PointerProperties[] props = {new MotionEvent.PointerProperties()};
        props[0].id = 0;
        props[0].toolType = MotionEvent.TOOL_TYPE_MOUSE;

        MotionEvent.PointerCoords[] coords = {new MotionEvent.PointerCoords()};
        coords[0].x = scaled[0];
        coords[0].y = scaled[1];
        coords[0].setAxisValue(MotionEvent.AXIS_HSCROLL, hscroll);
        coords[0].setAxisValue(MotionEvent.AXIS_VSCROLL, vscroll);

        MotionEvent ev = MotionEvent.obtain(
                now, now, MotionEvent.ACTION_SCROLL, 1, props, coords,
                0, buttons, 1f, 1f, 0, 0, InputDevice.SOURCE_MOUSE, 0
        );
        AndroidApis.injectInputEvent(ev, 0);
        ev.recycle();
    }

    private synchronized void sendClipboard(String text) throws IOException {
        byte[] b = text.getBytes(StandardCharsets.UTF_8);
        out.writeByte(DEVICE_MSG_CLIPBOARD);
        out.writeInt(b.length);
        out.write(b);
        out.flush();
    }

    private synchronized void sendAckClipboard(long sequence) throws IOException {
        out.writeByte(DEVICE_MSG_ACK_CLIPBOARD);
        out.writeLong(sequence);
        out.flush();
    }

    public synchronized void sendUhidOutput(int id, byte[] data) throws IOException {
        out.writeByte(DEVICE_MSG_UHID_OUTPUT);
        out.writeShort(id);
        out.writeShort(data.length);
        out.write(data);
        out.flush();
    }
}
