package com.asc.server;

import android.graphics.Rect;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.os.IBinder;
import android.view.InputEvent;
import android.view.Surface;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.lang.reflect.Constructor;
import java.lang.reflect.Method;

public final class AndroidApis {
    private static Object inputManager;
    private static Method injectInputEventMethod;

    private static Object powerManager;
    private static Method isScreenOnMethod;

    private static Object clipboardManager;
    private static Method getPrimaryClipMethod;
    private static Method setPrimaryClipMethod;

    private static Class<?> surfaceControlClass;

    static {
        try {
            surfaceControlClass = Class.forName("android.view.SurfaceControl");
        } catch (Throwable ignored) {
        }
    }

    public static IBinder getService(String name) throws Exception {
        Class<?> sm = Class.forName("android.os.ServiceManager");
        Method m = sm.getDeclaredMethod("getService", String.class);
        return (IBinder) m.invoke(null, name);
    }

    public static int[] getDisplaySize(int displayId) {
        try {
            Class<?> dmgClass = Class.forName("android.hardware.display.DisplayManagerGlobal");
            Object dmg = dmgClass.getDeclaredMethod("getInstance").invoke(null);
            Object info = dmgClass.getDeclaredMethod("getDisplayInfo", int.class).invoke(dmg, displayId);
            if (info != null) {
                int w = info.getClass().getField("logicalWidth").getInt(info);
                int h = info.getClass().getField("logicalHeight").getInt(info);
                return new int[]{w, h};
            }
        } catch (Throwable e) {
            System.err.println("[asc-server] getDisplaySize fallback: " + e);
        }
        return new int[]{1080, 2400};
    }

    public static IBinder createDisplay(String name, boolean secure) throws Exception {
        try {
            Method m = surfaceControlClass.getDeclaredMethod("createDisplay", String.class, boolean.class);
            return (IBinder) m.invoke(null, name, secure);
        } catch (NoSuchMethodException e) {
            Method m = surfaceControlClass.getDeclaredMethod("createDisplay", String.class, boolean.class, float.class);
            return (IBinder) m.invoke(null, name, secure, 0f);
        }
    }

    public static void destroyDisplay(IBinder displayToken) {
        if (displayToken == null || surfaceControlClass == null) return;
        try {
            Method m = surfaceControlClass.getDeclaredMethod("destroyDisplay", IBinder.class);
            m.invoke(null, displayToken);
        } catch (Throwable ignored) {
        }
    }

    public static void openTransaction() throws Exception {
        surfaceControlClass.getDeclaredMethod("openTransaction").invoke(null);
    }

    public static void closeTransaction() throws Exception {
        surfaceControlClass.getDeclaredMethod("closeTransaction").invoke(null);
    }

    public static void setDisplaySurface(IBinder display, Surface surface) throws Exception {
        surfaceControlClass.getDeclaredMethod("setDisplaySurface", IBinder.class, Surface.class)
                .invoke(null, display, surface);
    }

    public static void setDisplayLayerStack(IBinder display, int layerStack) throws Exception {
        surfaceControlClass.getDeclaredMethod("setDisplayLayerStack", IBinder.class, int.class)
                .invoke(null, display, layerStack);
    }

    public static void setDisplayProjection(IBinder display, int orientation, Rect layerStackRect, Rect displayRect) throws Exception {
        surfaceControlClass.getDeclaredMethod("setDisplayProjection", IBinder.class, int.class, Rect.class, Rect.class)
                .invoke(null, display, orientation, layerStackRect, displayRect);
    }

    public static VirtualDisplay createVirtualDisplay(String name, int width, int height, int dpi, Surface surface, boolean ownContentOnly) throws Exception {
        if (!ownContentOnly) {
            try {
                Method staticCreate = DisplayManager.class.getMethod(
                        "createVirtualDisplay",
                        String.class, int.class, int.class, int.class, Surface.class
                );
                Object vd = staticCreate.invoke(null, name, width, height, 0, surface);
                if (vd instanceof VirtualDisplay) {
                    return (VirtualDisplay) vd;
                }
            } catch (Throwable e) {
                System.err.println("[asc-server] DisplayManager.createVirtualDisplay(static) failed: " + e);
            }
        }

        int flags = DisplayManager.VIRTUAL_DISPLAY_FLAG_PUBLIC;
        if (ownContentOnly) {
            flags |= DisplayManager.VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY
                    | (1 << 8); // VIRTUAL_DISPLAY_FLAG_DESTROY_CONTENT_ON_REMOVAL
        } else {
            flags |= DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR;
        }

        try {
            Object ctx = getSystemContext();
            Constructor<DisplayManager> dmCtor = DisplayManager.class.getDeclaredConstructor(android.content.Context.class);
            dmCtor.setAccessible(true);
            DisplayManager dm = dmCtor.newInstance(ctx);
            VirtualDisplay vd = dm.createVirtualDisplay(name, width, height, dpi, surface, flags);
            if (vd != null) {
                return vd;
            }
        } catch (Throwable e) {
            System.err.println("[asc-server] DisplayManager(Context).createVirtualDisplay failed: " + e);
        }

        throw new UnsupportedOperationException("createVirtualDisplay not available on this Android version");
    }

    private static Object cachedSystemContext;

    private static synchronized Object getSystemContext() throws Exception {
        if (cachedSystemContext != null) {
            return cachedSystemContext;
        }
        if (android.os.Looper.getMainLooper() == null) {
            android.os.Looper.prepareMainLooper();
        }
        Class<?> atClass = Class.forName("android.app.ActivityThread");
        Object at = atClass.getDeclaredMethod("systemMain").invoke(null);
        cachedSystemContext = atClass.getDeclaredMethod("getSystemContext").invoke(at);
        return cachedSystemContext;
    }

    public static boolean setDisplayPowerMode(int mode) {
        try {
            IBinder display = getPhysicalDisplayToken();
            if (display == null) return false;
            Method m = surfaceControlClass.getDeclaredMethod("setDisplayPowerMode", IBinder.class, int.class);
            m.invoke(null, display, mode);
            return true;
        } catch (Throwable e) {
            System.err.println("[asc-server] setDisplayPowerMode failed: " + e);
            return false;
        }
    }

    private static IBinder getPhysicalDisplayToken() throws Exception {
        try {
            Method getIds = surfaceControlClass.getDeclaredMethod("getPhysicalDisplayIds");
            long[] ids = (long[]) getIds.invoke(null);
            if (ids != null && ids.length > 0) {
                Method getToken = surfaceControlClass.getDeclaredMethod("getPhysicalDisplayToken", long.class);
                return (IBinder) getToken.invoke(null, ids[0]);
            }
        } catch (NoSuchMethodException ignored) {
        }
        try {
            Method getBuiltIn = surfaceControlClass.getDeclaredMethod("getBuiltInDisplay", int.class);
            return (IBinder) getBuiltIn.invoke(null, 0);
        } catch (NoSuchMethodException ignored) {
        }
        return null;
    }

    public static String getStayAwakeSetting() {
        return runSettingsCmd("get", "global", "stay_on_while_plugged_in");
    }

    public static void setStayAwakeSetting(String value) {
        if (value != null && !value.isEmpty() && !"null".equals(value)) {
            runSettingsCmd("put", "global", "stay_on_while_plugged_in", value);
        }
    }

    private static String runSettingsCmd(String... args) {
        try {
            String[] cmd = new String[args.length + 1];
            cmd[0] = "settings";
            System.arraycopy(args, 0, cmd, 1, args.length);
            Process p = new ProcessBuilder(cmd).redirectErrorStream(true).start();
            try (BufferedReader br = new BufferedReader(new InputStreamReader(p.getInputStream()))) {
                String line = br.readLine();
                p.waitFor();
                return line != null ? line.trim() : null;
            }
        } catch (Throwable e) {
            return null;
        }
    }

    public static boolean injectInputEvent(InputEvent event, int mode) {
        try {
            if (inputManager == null || injectInputEventMethod == null) {
                initInputManager();
            }
            if (inputManager == null || injectInputEventMethod == null) {
                return false;
            }
            return (Boolean) injectInputEventMethod.invoke(inputManager, event, mode);
        } catch (Throwable e) {
            System.err.println("[asc-server] injectInputEvent failed: " + e);
            return false;
        }
    }

    private static synchronized void initInputManager() {
        if (inputManager != null && injectInputEventMethod != null) {
            return;
        }
        try {
            IBinder binder = getService("input");
            if (binder != null) {
                Class<?> stub = Class.forName("android.hardware.input.IInputManager$Stub");
                Object im = stub.getDeclaredMethod("asInterface", IBinder.class).invoke(null, binder);
                if (im != null) {
                    Method m = im.getClass().getMethod("injectInputEvent", InputEvent.class, int.class);
                    inputManager = im;
                    injectInputEventMethod = m;
                    return;
                }
            }
        } catch (Throwable e) {
            System.err.println("[asc-server] IInputManager Binder init fallback: " + e);
        }

        try {
            Class<?> imClass = Class.forName("android.hardware.input.InputManagerGlobal");
            Object im = imClass.getDeclaredMethod("getInstance").invoke(null);
            if (im != null) {
                Method m = imClass.getMethod("injectInputEvent", InputEvent.class, int.class);
                inputManager = im;
                injectInputEventMethod = m;
                return;
            }
        } catch (Throwable ignored) {
        }

        try {
            Class<?> imClass = Class.forName("android.hardware.input.InputManager");
            Object im = imClass.getDeclaredMethod("getInstance").invoke(null);
            if (im != null) {
                Method m = imClass.getMethod("injectInputEvent", InputEvent.class, int.class);
                inputManager = im;
                injectInputEventMethod = m;
            }
        } catch (Throwable e) {
            System.err.println("[asc-server] InputManager init failed: " + e);
        }
    }

    public static boolean isScreenOn() {
        try {
            if (powerManager == null) {
                IBinder b = getService("power");
                Class<?> stub = Class.forName("android.os.IPowerManager$Stub");
                powerManager = stub.getDeclaredMethod("asInterface", IBinder.class).invoke(null, b);
                isScreenOnMethod = powerManager.getClass().getDeclaredMethod("isInteractive");
            }
            return (Boolean) isScreenOnMethod.invoke(powerManager);
        } catch (Throwable e) {
            return true;
        }
    }

    public static String getClipboardText() {
        try {
            ensureClipboard();
            if (clipboardManager == null || getPrimaryClipMethod == null) return null;
            Object clip = invokeGetPrimaryClip();
            if (clip == null) return null;
            android.content.ClipData cd = (android.content.ClipData) clip;
            if (cd.getItemCount() == 0) return null;
            CharSequence cs = cd.getItemAt(0).getText();
            return cs != null ? cs.toString() : null;
        } catch (Throwable e) {
            return null;
        }
    }

    public static void setClipboardText(String text) {
        try {
            ensureClipboard();
            if (clipboardManager == null || setPrimaryClipMethod == null) return;
            android.content.ClipData cd = android.content.ClipData.newPlainText(null, text);
            invokeSetPrimaryClip(cd);
        } catch (Throwable e) {
            System.err.println("[asc-server] setClipboardText failed: " + e);
        }
    }

    private static Object invokeGetPrimaryClip() throws Exception {
        Class<?>[] pts = getPrimaryClipMethod.getParameterTypes();
        Object[] args = new Object[pts.length];
        int strIdx = 0;
        for (int i = 0; i < pts.length; i++) {
            if (pts[i] == String.class) {
                args[i] = (strIdx == 0) ? "com.android.shell" : null;
                strIdx++;
            } else if (pts[i] == int.class) {
                args[i] = 0;
            } else if (pts[i] == boolean.class) {
                args[i] = false;
            } else {
                args[i] = null;
            }
        }
        return getPrimaryClipMethod.invoke(clipboardManager, args);
    }

    private static void invokeSetPrimaryClip(android.content.ClipData cd) throws Exception {
        Class<?>[] pts = setPrimaryClipMethod.getParameterTypes();
        Object[] args = new Object[pts.length];
        args[0] = cd;
        int strIdx = 0;
        for (int i = 1; i < pts.length; i++) {
            if (pts[i] == String.class) {
                args[i] = (strIdx == 0) ? "com.android.shell" : null;
                strIdx++;
            } else if (pts[i] == int.class) {
                args[i] = 0;
            } else if (pts[i] == boolean.class) {
                args[i] = false;
            } else {
                args[i] = null;
            }
        }
        setPrimaryClipMethod.invoke(clipboardManager, args);
    }

    private static synchronized void ensureClipboard() throws Exception {
        if (clipboardManager != null && getPrimaryClipMethod != null && setPrimaryClipMethod != null) {
            return;
        }
        IBinder b = getService("clipboard");
        if (b == null) return;
        Class<?> stub = Class.forName("android.content.IClipboard$Stub");
        clipboardManager = stub.getDeclaredMethod("asInterface", IBinder.class).invoke(null, b);
        for (Method m : clipboardManager.getClass().getMethods()) {
            String name = m.getName();
            if ("getPrimaryClip".equals(name)) {
                if (getPrimaryClipMethod == null || m.getParameterTypes().length > getPrimaryClipMethod.getParameterTypes().length) {
                    getPrimaryClipMethod = m;
                }
            } else if ("setPrimaryClip".equals(name)) {
                Class<?>[] pts = m.getParameterTypes();
                if (pts.length >= 2 && pts[0] == android.content.ClipData.class) {
                    if (setPrimaryClipMethod == null || pts.length > setPrimaryClipMethod.getParameterTypes().length) {
                        setPrimaryClipMethod = m;
                    }
                }
            }
        }
    }
}
