package com.asc.server;

import android.media.AudioFormat;
import android.media.AudioRecord;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.media.MediaRecorder;

import java.io.DataOutputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.nio.ByteBuffer;

public final class AudioStreamer implements Runnable {
    private static final int SAMPLE_RATE = 48_000;
    private static final int CHANNELS = 2;
    private static final long FLAG_CONFIG = 1L << 63;
    private static final long PTS_MASK = 0x3FFFFFFFFFFFFFFFL;

    private final Options options;
    private final OutputStream out;
    private volatile boolean running = true;

    public AudioStreamer(Options options, OutputStream out) {
        this.options = options;
        this.out = out;
    }

    public void stop() {
        running = false;
    }

    @Override
    public void run() {
        AudioRecord recorder = null;
        MediaCodec codec = null;
        try {
            DataOutputStream dos = new DataOutputStream(out);
            int minBuf = AudioRecord.getMinBufferSize(
                    SAMPLE_RATE,
                    AudioFormat.CHANNEL_IN_STEREO,
                    AudioFormat.ENCODING_PCM_16BIT
            );
            int bufSize = Math.max(minBuf * 2, 16384);
            try {
                recorder = new AudioRecord(
                        MediaRecorder.AudioSource.REMOTE_SUBMIX,
                        SAMPLE_RATE,
                        AudioFormat.CHANNEL_IN_STEREO,
                        AudioFormat.ENCODING_PCM_16BIT,
                        bufSize
                );
                if (recorder.getState() != AudioRecord.STATE_INITIALIZED) {
                    recorder.release();
                    recorder = null;
                }
            } catch (Throwable ignored) {
                recorder = null;
            }

            if (recorder == null) {
                dos.writeInt(0);
                dos.flush();
                return;
            }

            boolean rawMode = "raw".equals(options.audioCodec);
            int codecId = codecIdFor(options.audioCodec);
            dos.writeInt(codecId);
            dos.flush();

            recorder.startRecording();

            if (rawMode) {
                byte[] pcm = new byte[3840];
                long ptsUs = 0;
                while (running) {
                    int read = recorder.read(pcm, 0, pcm.length);
                    if (read > 0) {
                        dos.writeLong(ptsUs & PTS_MASK);
                        dos.writeInt(read);
                        dos.write(pcm, 0, read);
                        dos.flush();
                        ptsUs += (read * 1_000_000L) / (SAMPLE_RATE * CHANNELS * 2L);
                    }
                }
                return;
            }

            String mime = mimeForCodec(options.audioCodec);
            MediaFormat fmt = MediaFormat.createAudioFormat(mime, SAMPLE_RATE, CHANNELS);
            fmt.setInteger(MediaFormat.KEY_BIT_RATE, 128_000);
            if ("aac".equals(options.audioCodec)) {
                fmt.setInteger(MediaFormat.KEY_AAC_PROFILE, MediaCodecInfo.CodecProfileLevel.AACObjectLC);
            }
            codec = MediaCodec.createEncoderByType(mime);
            codec.configure(fmt, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
            codec.start();

            byte[] pcm = new byte[3840];
            byte[] pkt = new byte[8192];
            MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
            long ptsUs = 0;

            while (running) {
                int inIdx = codec.dequeueInputBuffer(5_000);
                if (inIdx >= 0) {
                    int read = recorder.read(pcm, 0, pcm.length);
                    if (read > 0) {
                        ByteBuffer inBuf = codec.getInputBuffer(inIdx);
                        if (inBuf != null) {
                            inBuf.clear();
                            inBuf.put(pcm, 0, read);
                            codec.queueInputBuffer(inIdx, 0, read, ptsUs, 0);
                            ptsUs += (read * 1_000_000L) / (SAMPLE_RATE * CHANNELS * 2L);
                        }
                    } else {
                        codec.queueInputBuffer(inIdx, 0, 0, ptsUs, 0);
                    }
                }

                int outIdx;
                while ((outIdx = codec.dequeueOutputBuffer(info, 0)) >= 0) {
                    ByteBuffer outBuf = codec.getOutputBuffer(outIdx);
                    if (outBuf != null && info.size > 0) {
                        outBuf.position(info.offset);
                        outBuf.limit(info.offset + info.size);
                        if (pkt.length < info.size) pkt = new byte[info.size];
                        outBuf.get(pkt, 0, info.size);
                        long ptsAndFlags = info.presentationTimeUs & PTS_MASK;
                        if ((info.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0) {
                            ptsAndFlags |= FLAG_CONFIG;
                        }
                        dos.writeLong(ptsAndFlags);
                        dos.writeInt(info.size);
                        dos.write(pkt, 0, info.size);
                        dos.flush();
                    }
                    codec.releaseOutputBuffer(outIdx, false);
                }
            }
        } catch (IOException e) {
        } catch (Throwable e) {
            System.err.println("[asc-server] AudioStreamer error: " + e);
        } finally {
            if (recorder != null) {
                try {
                    recorder.stop();
                } catch (Throwable ignored) {
                }
                recorder.release();
            }
            if (codec != null) {
                try {
                    codec.stop();
                } catch (Throwable ignored) {
                }
                codec.release();
            }
        }
    }

    private static String mimeForCodec(String codec) {
        switch (codec) {
            case "aac":
                return MediaFormat.MIMETYPE_AUDIO_AAC;
            case "flac":
                return MediaFormat.MIMETYPE_AUDIO_FLAC;
            default:
                return MediaFormat.MIMETYPE_AUDIO_OPUS;
        }
    }

    private static int codecIdFor(String codec) {
        switch (codec) {
            case "aac":
                return 0x00616163;
            case "flac":
                return 0x666c6163;
            case "raw":
                return 0x00726177;
            default:
                return 0x6f707573;
        }
    }
}
