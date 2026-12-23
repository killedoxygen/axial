/* Cocoa windows have no icon. GLFW reports the call as an error, and clients
 * before 1.18 treat any error while they start as fatal. */
void glfwSetWindowIcon(void *window, int count, const void *images) {}
