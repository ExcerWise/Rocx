package dev.rocx.sandbox;

import android.os.ParcelFileDescriptor;
import android.os.SharedMemory;

interface IIsolatedSandbox {
    int processPipe(in ParcelFileDescriptor requestReadFd, in ParcelFileDescriptor responseWriteFd, long maxResponseBytes);
    int processSharedMemory(in SharedMemory requestMem, int requestLen, in ParcelFileDescriptor responseWriteFd, long maxResponseBytes);
}
