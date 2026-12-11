package com.asc.server;

public final class Options {
    public String socketName = "scrcpy";
    public String videoCodec = "h264";
    public int videoBitRate = 8_000_000;
    public int maxSize = 1280;
    public int maxFps = 60;
    public boolean audio = true;
    public String audioCodec = "opus";
    public boolean control = true;
    public boolean stayAwake = true;
    public boolean turnScreenOff = false;
    public boolean cleanup = true;
    public boolean clipboardAutosync = true;
    public int displayId = 0;
    public String newDisplay = null;
    public String videoCodecOptions = null;

    public static Options parse(String[] args) {
        Options o = new Options();
        for (String arg : args) {
            int eq = arg.indexOf('=');
            if (eq <= 0) {
                continue;
            }
            String k = arg.substring(0, eq);
            String v = arg.substring(eq + 1);
            switch (k) {
                case "socket_name":
                    o.socketName = v;
                    break;
                case "video_codec":
                    o.videoCodec = v;
                    break;
                case "video_bit_rate":
                    o.videoBitRate = parseInt(v, o.videoBitRate);
                    break;
                case "max_size":
                    o.maxSize = parseInt(v, o.maxSize);
                    break;
                case "max_fps":
                    o.maxFps = parseInt(v, o.maxFps);
                    break;
                case "audio":
                    o.audio = Boolean.parseBoolean(v);
                    break;
                case "audio_codec":
                    o.audioCodec = v;
                    break;
                case "control":
                    o.control = Boolean.parseBoolean(v);
                    break;
                case "stay_awake":
                    o.stayAwake = Boolean.parseBoolean(v);
                    break;
                case "turn_screen_off":
                    o.turnScreenOff = Boolean.parseBoolean(v);
                    break;
                case "cleanup":
                    o.cleanup = Boolean.parseBoolean(v);
                    break;
                case "clipboard_autosync":
                    o.clipboardAutosync = Boolean.parseBoolean(v);
                    break;
                case "display_id":
                    o.displayId = parseInt(v, o.displayId);
                    break;
                case "new_display":
                    o.newDisplay = v;
                    break;
                case "video_codec_options":
                    o.videoCodecOptions = v;
                    break;
                default:
                    break;
            }
        }
        return o;
    }

    private static int parseInt(String s, int fallback) {
        try {
            return Integer.parseInt(s);
        } catch (NumberFormatException e) {
            return fallback;
        }
    }
}
