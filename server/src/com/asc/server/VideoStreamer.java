package com.asc.server;

import android.graphics.Rect;
import android.hardware.display.VirtualDisplay;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.os.Build;
import android.os.IBinder;
import android.view.Surface;

import java.io.DataOutputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;

public final class VideoStreamer implements Runnable {
    private static final long FLAG_CONFIG = 1L << 63;
    private static final long FLAG_KEYFRAME = 1L << 62;
    private static final long PTS_MASK = 0x3FFFFFFFFFFFFFFFL;

    private final Options options;
    private final OutputStream out;
    private volatile boolean running = true;

    public VideoStreamer(Options options, OutputStream out) {
        this.options = options;
        this.out = out;
    }

    public void stop() {
        running = false;
    }

    @Override
    public void run() {
        try {
            int[] rawSize = AndroidApis.getDisplaySize(options.displayId);
            int screenWidth = rawSize[0];
            int screenHeight = rawSize[1];
            int newDisplayDpi = 240;
            boolean isNewDisplay = options.newDisplay != null;

            if (isNewDisplay && !options.newDisplay.isEmpty()) {
                int[] parsed = parseNewDisplay(options.newDisplay, screenWidth, screenHeight);
                screenWidth = parsed[0];
                screenHeight = parsed[1];
                newDisplayDpi = parsed[2];
            }

            int[] encSize = computeEncodedSize(screenWidth, screenHeight, options.maxSize);
            int width = encSize[0];
            int height = encSize[1];

            String mime = mimeForCodec(options.videoCodec);
            int codecId = codecIdFor(options.videoCodec);

            DataOutputStream dos = new DataOutputStream(out);
            byte[] nameBytes = new byte[64];
            byte[] model = Build.MODEL.getBytes(StandardCharsets.UTF_8);
            System.arraycopy(model, 0, nameBytes, 0, Math.min(model.length, 63));
            dos.write(nameBytes);
            dos.writeInt(codecId);
            dos.writeInt(width);
            dos.writeInt(height);
            dos.flush();

            byte[] packetBuf = new byte[65536];
            MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();

            while (running) {
                MediaCodec codec = null;
                Surface surface = null;
                IBinder display = null;
                VirtualDisplay virtualDisplay = null;
                try {
                    MediaFormat format = MediaFormat.createVideoFormat(mime, width, height);
                    format.setInteger(MediaFormat.KEY_BIT_RATE, options.videoBitRate);
                    format.setInteger(MediaFormat.KEY_FRAME_RATE, options.maxFps > 0 ? options.maxFps : 60);
                    format.setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface);
                    format.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1);
                    format.setLong(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, 100_000L);
                    if (options.maxFps > 0) {
                        format.setFloat("max-fps-to-encoder", (float) options.maxFps);
                    }
                    if ("h264".equals(options.videoCodec)) {
                        format.setInteger(MediaFormat.KEY_PROFILE, MediaCodecInfo.CodecProfileLevel.AVCProfileBaseline);
                        format.setInteger(MediaFormat.KEY_LEVEL, MediaCodecInfo.CodecProfileLevel.AVCLevel42);
                    }

                    codec = MediaCodec.createEncoderByType(mime);
                    codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
                    surface = codec.createInputSurface();
                    codec.start();

                    if (isNewDisplay) {
                        virtualDisplay = AndroidApis.createVirtualDisplay("asc-virtual", width, height, newDisplayDpi, surface, true);
                    } else {
                        try {
                            display = AndroidApis.createDisplay("asc-mirror", true);
                            AndroidApis.openTransaction();
                            try {
                                AndroidApis.setDisplaySurface(display, surface);
                                AndroidApis.setDisplayProjection(display, 0, new Rect(0, 0, screenWidth, screenHeight), new Rect(0, 0, width, height));
                                AndroidApis.setDisplayLayerStack(display, 0);
                            } finally {
                                AndroidApis.closeTransaction();
                            }
                        } catch (Throwable scErr) {
                            AndroidApis.destroyDisplay(display);
                            display = null;
                            virtualDisplay = AndroidApis.createVirtualDisplay("asc-mirror", width, height, newDisplayDpi, surface, false);
                        }
                    }

                    long lastSizeCheck = System.currentTimeMillis();
                    boolean rotated = false;

                    while (running && !rotated) {
                        int outIdx = codec.dequeueOutputBuffer(info, 25_000);
                        if (outIdx >= 0) {
                            ByteBuffer buf = codec.getOutputBuffer(outIdx);
                            if (buf != null && info.size > 0) {
                                buf.position(info.offset);
                                buf.limit(info.offset + info.size);
                                if (packetBuf.length < info.size) {
                                    packetBuf = new byte[info.size];
                                }
                                buf.get(packetBuf, 0, info.size);

                                long ptsAndFlags = info.presentationTimeUs & PTS_MASK;
                                if ((info.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0) {
                                    ptsAndFlags |= FLAG_CONFIG;
                                }
                                if ((info.flags & MediaCodec.BUFFER_FLAG_KEY_FRAME) != 0) {
                                    ptsAndFlags |= FLAG_KEYFRAME;
                                }
                                dos.writeLong(ptsAndFlags);
                                dos.writeInt(info.size);
                                dos.write(packetBuf, 0, info.size);
                                dos.flush();
                            }
                            codec.releaseOutputBuffer(outIdx, false);
                        }

                        if (!isNewDisplay) {
                            long now = System.currentTimeMillis();
                            if (now - lastSizeCheck >= 250) {
                                lastSizeCheck = now;
                                int[] cur = AndroidApis.getDisplaySize(options.displayId);
                                if (cur[0] > 0 && cur[1] > 0 && (cur[0] != screenWidth || cur[1] != screenHeight)) {
                                    screenWidth = cur[0];
                                    screenHeight = cur[1];
                                    int[] nextEnc = computeEncodedSize(screenWidth, screenHeight, options.maxSize);
                                    width = nextEnc[0];
                                    height = nextEnc[1];
                                    rotated = true;
                                }
                            }
                        }
                    }
                } finally {
                    if (virtualDisplay != null) {
                        virtualDisplay.release();
                    }
                    AndroidApis.destroyDisplay(display);
                    if (codec != null) {
                        try {
                            codec.stop();
                        } catch (Throwable ignored) {
                        }
                        try {
                            codec.release();
                        } catch (Throwable ignored) {
                        }
                    }
                    if (surface != null) {
                        surface.release();
                    }
                }
            }
        } catch (IOException e) {
        } catch (Throwable e) {
            System.err.println("[asc-server] VideoStreamer error: " + e);
            e.printStackTrace(System.err);
        }
    }

    private static int[] parseNewDisplay(String spec, int defaultW, int defaultH) {
        int w = defaultW;
        int h = defaultH;
        int dpi = 240;
        try {
            String sizePart = spec;
            int slash = spec.indexOf('/');
            if (slash >= 0) {
                dpi = Integer.parseInt(spec.substring(slash + 1));
                sizePart = spec.substring(0, slash);
            }
            int xIdx = sizePart.indexOf('x');
            if (xIdx > 0) {
                w = Integer.parseInt(sizePart.substring(0, xIdx));
                h = Integer.parseInt(sizePart.substring(xIdx + 1));
            }
        } catch (Throwable ignored) {
        }
        return new int[]{w, h, dpi};
    }

    private static int[] computeEncodedSize(int w, int h, int maxSize) {
        if (maxSize > 0 && (w > maxSize || h > maxSize)) {
            if (w >= h) {
                h = Math.round((float) h * maxSize / w);
                w = maxSize;
            } else {
                w = Math.round((float) w * maxSize / h);
                h = maxSize;
            }
        }
        w &= ~7;
        h &= ~7;
        return new int[]{Math.max(w, 16), Math.max(h, 16)};
    }

    private static String mimeForCodec(String codec) {
        switch (codec) {
            case "h265":
                return MediaFormat.MIMETYPE_VIDEO_HEVC;
            case "av1":
                return MediaFormat.MIMETYPE_VIDEO_AV1;
            default:
                return MediaFormat.MIMETYPE_VIDEO_AVC;
        }
    }

    private static int codecIdFor(String codec) {
        switch (codec) {
            case "h265":
                return 0x68323635;
            case "av1":
                return 0x00617631;
            default:
                return 0x68323634;
        }
    }
}
