package com.asc.server;

import android.system.Os;
import android.system.OsConstants;

import java.io.FileDescriptor;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

public final class UhidManager {
    private static final int UHID_DESTROY = 1;
    private static final int UHID_OUTPUT = 6;
    private static final int UHID_CREATE2 = 11;
    private static final int UHID_INPUT2 = 12;
    private static final int UHID_EVENT_SIZE = 4384;

    private final Map<Integer, FileDescriptor> devices = new ConcurrentHashMap<>();
    private final ControlHandler controlHandler;

    public UhidManager(ControlHandler controlHandler) {
        this.controlHandler = controlHandler;
    }

    public void create(int id, int vendorId, int productId, String name, byte[] reportDesc) {
        destroy(id);
        try {
            FileDescriptor fd = Os.open("/dev/uhid", OsConstants.O_RDWR, 0);
            devices.put(id, fd);

            ByteBuffer buf = ByteBuffer.allocate(UHID_EVENT_SIZE).order(ByteOrder.LITTLE_ENDIAN);
            buf.putInt(UHID_CREATE2);

            byte[] nameBytes = name.getBytes(StandardCharsets.UTF_8);
            byte[] nameField = new byte[128];
            System.arraycopy(nameBytes, 0, nameField, 0, Math.min(nameBytes.length, 127));
            buf.put(nameField);
            buf.position(4 + 128 + 64 + 64);

            int rdLen = Math.min(reportDesc.length, 4096);
            buf.putShort((short) rdLen);
            buf.putShort((short) 3);
            buf.putInt(vendorId);
            buf.putInt(productId);
            buf.putInt(0);
            buf.putInt(0);
            buf.put(reportDesc, 0, rdLen);

            Os.write(fd, buf.array(), 0, UHID_EVENT_SIZE);

            Thread reader = new Thread(() -> readLoop(id, fd), "asc-uhid-" + id);
            reader.setDaemon(true);
            reader.start();
        } catch (Throwable e) {
            System.err.println("[asc-server] UHID create(" + id + ") failed: " + e);
        }
    }

    public void input(int id, byte[] data) {
        FileDescriptor fd = devices.get(id);
        if (fd == null) return;
        try {
            int len = Math.min(data.length, 4096);
            ByteBuffer buf = ByteBuffer.allocate(UHID_EVENT_SIZE).order(ByteOrder.LITTLE_ENDIAN);
            buf.putInt(UHID_INPUT2);
            buf.putShort((short) len);
            buf.put(data, 0, len);
            Os.write(fd, buf.array(), 0, UHID_EVENT_SIZE);
        } catch (Throwable e) {
            System.err.println("[asc-server] UHID input(" + id + ") failed: " + e);
        }
    }

    public void destroy(int id) {
        FileDescriptor fd = devices.remove(id);
        if (fd == null) return;
        try {
            ByteBuffer buf = ByteBuffer.allocate(UHID_EVENT_SIZE).order(ByteOrder.LITTLE_ENDIAN);
            buf.putInt(UHID_DESTROY);
            Os.write(fd, buf.array(), 0, UHID_EVENT_SIZE);
        } catch (Throwable ignored) {
        }
        try {
            Os.close(fd);
        } catch (Throwable ignored) {
        }
    }

    public void closeAll() {
        for (Integer id : devices.keySet().toArray(new Integer[0])) {
            destroy(id);
        }
    }

    private void readLoop(int id, FileDescriptor fd) {
        byte[] raw = new byte[UHID_EVENT_SIZE];
        while (devices.get(id) == fd) {
            try {
                int n = Os.read(fd, raw, 0, raw.length);
                if (n <= 0) break;
                ByteBuffer bb = ByteBuffer.wrap(raw, 0, n).order(ByteOrder.LITTLE_ENDIAN);
                int type = bb.getInt();
                if (type == UHID_OUTPUT && n >= 4 + 4096 + 2) {
                    byte[] data = new byte[4096];
                    bb.get(data);
                    int size = bb.getShort() & 0xFFFF;
                    int copyLen = Math.min(size, 4096);
                    byte[] out = new byte[copyLen];
                    System.arraycopy(data, 0, out, 0, copyLen);
                    controlHandler.sendUhidOutput(id, out);
                }
            } catch (IOException e) {
                break;
            } catch (Throwable e) {
                break;
            }
        }
    }
}
