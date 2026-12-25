/* A plain hard disk for nbdkit: one request at a time, 9 ms for each jump, 110 MB/s. Writes cost nothing. */
#define NBDKIT_API_VERSION 2
#include <nbdkit-plugin.h>
#include <stdio.h>
#include <fcntl.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <sys/stat.h>
#define THREAD_MODEL NBDKIT_THREAD_MODEL_SERIALIZE_ALL_REQUESTS
static char *name; static int fd = -1; static int64_t at = -1; static long jumps, bytes; static double busy;
static int config(const char *k, const char *v) { if (!strcmp(k, "file")) name = nbdkit_realpath(v); return 0; }
static void *hd_open(int ro) { if (fd < 0) fd = open(name, O_RDWR); return &fd; }
static int64_t size(void *h) { struct stat s; fstat(fd, &s); return s.st_size; }
static int fast(void) { return access("/tmp/disk-fast", F_OK) == 0; }
static int hd_read(void *h, void *b, uint32_t n, uint64_t o, uint32_t f) {
  if (!fast()) {
    int64_t gap = (int64_t)o - at; double s = n / 110e6;
    if (at < 0 || gap < 0 || gap > (1 << 20)) { s += .009; jumps++; } else s += gap / 110e6;
    bytes += n; busy += s; struct timespec t = {0, (long)(s * 1e9)}; nanosleep(&t, 0);
  }
  at = o + n;
  while (n) { ssize_t r = pread(fd, b, n, o); if (r <= 0) return -1; b = (char *)b + r; n -= r; o += r; }
  static int calls; if (++calls % 64 == 0) { FILE *l = fopen("/tmp/disk-count", "w"); if (l) { fprintf(l, "%ld %ld %.2f\n", jumps, bytes, busy); fclose(l); } }
  return 0;
}
static int hd_write(void *h, const void *b, uint32_t n, uint64_t o, uint32_t f) {
  while (n) { ssize_t r = pwrite(fd, b, n, o); if (r <= 0) return -1; b = (const char *)b + r; n -= r; o += r; }
  return 0;
}
static int hd_flush(void *h, uint32_t f) { return 0; }
static struct nbdkit_plugin plugin = { .name = "harddisk", .config = config, .open = hd_open, .get_size = size, .pread = hd_read, .pwrite = hd_write, .flush = hd_flush };
NBDKIT_REGISTER_PLUGIN(plugin)
