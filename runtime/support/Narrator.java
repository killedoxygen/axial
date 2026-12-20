package com.mojang.text2speech;

// Compile-only signatures. The compiler selects the installed speech API.
public interface Narrator {
    static Narrator getNarrator() { throw new AssertionError(); }
    void say(String text, boolean interrupt);
    void say(String text, boolean interrupt, float volume);
    boolean active();
    void clear();
    void destroy();
}
