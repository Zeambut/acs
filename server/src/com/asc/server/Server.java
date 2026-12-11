package com.asc.server;

import android.net.LocalServerSocket;
import android.net.LocalSocket;

import java.io.IOException;

public final class Server {
    public static void main(String[] args) {
        try {
            if (android.os.Looper.getMainLooper() == null) {
                android.os.Looper.prepareMainLooper();
            }
        } catch (Throwable ignored) {
        }
        Options options = Options.parse(args);
        System.out.println("[asc-server] Android Screen Copy starting on localabstract:" + options.socketName);

        String prevStayAwake = null;
        if (options.stayAwake) {
            prevStayAwake = AndroidApis.getStayAwakeSetting();
            AndroidApis.setStayAwakeSetting("7");
        }
        if (options.turnScreenOff) {
            AndroidApis.setDisplayPowerMode(0);
        }

        LocalServerSocket serverSocket = null;
        LocalSocket videoSocket = null;
        LocalSocket audioSocket = null;
        LocalSocket controlSocket = null;

        try {
            serverSocket = new LocalServerSocket(options.socketName);

            videoSocket = serverSocket.accept();
            videoSocket.getOutputStream().write(0);
            videoSocket.getOutputStream().flush();

            if (options.audio) {
                audioSocket = serverSocket.accept();
            }
            if (options.control) {
                controlSocket = serverSocket.accept();
            }

            VideoStreamer video = new VideoStreamer(options, videoSocket.getOutputStream());
            Thread videoThread = new Thread(video, "asc-video");
            videoThread.start();

            Thread audioThread = null;
            AudioStreamer audio = null;
            if (audioSocket != null) {
                audio = new AudioStreamer(options, audioSocket.getOutputStream());
                audioThread = new Thread(audio, "asc-audio");
                audioThread.start();
            }

            Thread controlThread = null;
            ControlHandler control = null;
            if (controlSocket != null) {
                control = new ControlHandler(controlSocket.getInputStream(), controlSocket.getOutputStream());
                controlThread = new Thread(control, "asc-control");
                controlThread.start();
            }

            videoThread.join();
            if (audio != null) audio.stop();
            if (control != null) control.stop();
            if (audioThread != null) audioThread.join(1000);
            if (controlThread != null) controlThread.join(1000);
        } catch (Throwable e) {
            System.err.println("[asc-server] Fatal error: " + e);
            e.printStackTrace(System.err);
            System.exit(1);
        } finally {
            if (options.cleanup) {
                if (options.turnScreenOff) {
                    AndroidApis.setDisplayPowerMode(2);
                }
                if (prevStayAwake != null) {
                    AndroidApis.setStayAwakeSetting(prevStayAwake);
                }
            }
            closeQuietly(videoSocket);
            closeQuietly(audioSocket);
            closeQuietly(controlSocket);
            if (serverSocket != null) {
                try {
                    serverSocket.close();
                } catch (IOException ignored) {
                }
            }
        }
    }

    private static void closeQuietly(LocalSocket s) {
        if (s != null) {
            try {
                s.close();
            } catch (IOException ignored) {
            }
        }
    }
}
