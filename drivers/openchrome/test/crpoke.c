/* crpoke: read the command regulator's ring state, and optionally restart it at a pause command.
 * Debugging aid for AGPRing (patch 0016): 0x41C bits 31:29 clear = fetcher idle (after boot or a
 * clean X exit); 0xc00e8000 = paused in ring mode. Usage: crpoke  |  crpoke HI LO */
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <unistd.h>
#define MMIO 0xdd000000UL /* the BM5's MMIO BAR (lspci -v -s 01:00.0, the 16M non-prefetchable region) */
int main(int argc, char **argv) {
    int fd = open("/dev/mem", O_RDWR | O_SYNC);
    if (fd < 0) { perror("/dev/mem"); return 1; }
    volatile uint32_t *r = mmap(NULL, 0x1000, PROT_READ | PROT_WRITE, MAP_SHARED, fd, MMIO);
    if (r == MAP_FAILED) { perror("mmap"); return 1; }
#define REG(o) r[(o) >> 2]
    printf("reader 0x%08x 41c 0x%08x status 0x%08x\n", REG(0x418), REG(0x41c), REG(0x400));
    if (argc == 3) {
        uint32_t hi = strtoul(argv[1], 0, 0), lo = strtoul(argv[2], 0, 0);
        REG(0x43c) = 0x10 << 16;
        REG(0x440) = hi;
        REG(0x440) = lo;
        (void)REG(0x440);
        usleep(1000);
        printf("after: reader 0x%08x 41c 0x%08x status 0x%08x\n", REG(0x418), REG(0x41c), REG(0x400));
    }
    return 0;
}
