package jdk.test.whitebox;

/** The part of Java's own test class that changes settings. */
public class WhiteBox {
    private static native void registerNatives();
    static { registerNatives(); }
    public native void setIntxVMFlag(String name, long value);
    public native void setBooleanVMFlag(String name, boolean value);
}
