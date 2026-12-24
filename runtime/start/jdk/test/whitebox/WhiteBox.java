package jdk.test.whitebox;

/** The part of this class that Axial needs. The VM implements it, and only for exactly this name. */
public final class WhiteBox {
    static { registerNatives(); }

    private static native void registerNatives();

    public native void setBooleanVMFlag(String name, boolean value);

    public native void setIntxVMFlag(String name, long value);

    public native boolean enqueueMethodForCompilation0(java.lang.reflect.Executable method, int level, int from);
}
