#include <dlfcn.h>

// LWJGL 3.1.2 calls it without the pointer for a description.
int glfwGetError(void) {
    int (*getError)(const char **) = dlsym(RTLD_NEXT, "glfwGetError");
    return getError ? getError(0) : 0x10008; // GLFW_PLATFORM_ERROR
}
