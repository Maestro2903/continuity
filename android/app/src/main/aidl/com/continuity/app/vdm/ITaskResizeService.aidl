package com.continuity.app.vdm;

import android.os.Bundle;
import android.os.ParcelFileDescriptor;
import com.continuity.app.vdm.IClipboardCallback;

interface ITaskResizeService {
    boolean setDisplayFullscreen(int displayId);
    boolean resizeDisplayTask(int displayId, int width, int height);
    boolean hasTasksOnDisplay(int displayId);
    ParcelFileDescriptor startAudioCapture(int uid, int sampleRate, int channels);
    void stopAudioCapture();
    int getShowImeWithHardKeyboard();
    boolean setShowImeWithHardKeyboard(int value);
    boolean focusDisplay(int displayId);
    Bundle getClipboardPayload();
    boolean setClipboardClip(String mimeType, String text, String htmlText, String uriString);
    void registerClipboardCallback(IClipboardCallback callback);
    byte[] handleFsRequest(in byte[] reqBytes);
    ParcelFileDescriptor openFsSocket();
    String getWifiSsid();
    void registerClientDeath(IBinder clientToken);
    void destroy();
}
