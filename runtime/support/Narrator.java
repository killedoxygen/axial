package com.mojang.text2speech;

// Only for compiling: the compiler replaces or removes what the game doesn't have.
public interface Narrator {
    static Narrator getNarrator() { throw new AssertionError(); }
    void say(String text);
    void say(String text, boolean interrupt);
    void say(String text, boolean interrupt, float volume);
    boolean active();
    void clear();
    void destroy();
}
