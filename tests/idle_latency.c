// Measures the latency of the first uncached 4 KiB read after the SSD has been idle,
// which is what APST idle timeouts affect. Run before and after installing a kext build.
//
//   clang -O2 -o idle_latency tests/idle_latency.c && ./idle_latency [file-on-ssd]
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

enum { BLOCK = 4096, FILE_MB = 256, SAMPLES = 7 };

static double now_us(void) {
	return clock_gettime_nsec_np(CLOCK_UPTIME_RAW) / 1000.0;
}

static int cmp(const void* a, const void* b) {
	double x = *(const double*)a, y = *(const double*)b;
	return (x > y) - (x < y);
}

int main(int argc, char** argv) {
	const char* path = argc > 1 ? argv[1] : "idle_latency.bin";
	const off_t size = (off_t)FILE_MB << 20;
	int fd = open(path, O_RDWR | O_CREAT, 0600);
	if (fd < 0) { perror("open"); return 1; }
	fcntl(fd, F_NOCACHE, 1);

	struct stat st;
	if (fstat(fd, &st) || st.st_size < size) {
		char* buf = malloc(1 << 20);
		for (int i = 0; i < (1 << 20); i++) buf[i] = (char)rand();
		for (int i = 0; i < FILE_MB; i++)
			if (pwrite(fd, buf, 1 << 20, (off_t)i << 20) != (1 << 20)) { perror("write"); return 1; }
		fsync(fd);
		free(buf);
	}

	void* block;
	if (posix_memalign(&block, BLOCK, BLOCK)) return 1;
	const double idles_ms[] = {0, 50, 150, 500, 1500, 3000, 12000};
	srandom((unsigned)time(NULL));

	printf("%10s %10s %10s %10s\n", "idle_ms", "min_us", "median_us", "max_us");
	for (size_t i = 0; i < sizeof(idles_ms) / sizeof(*idles_ms); i++) {
		double lat[SAMPLES];
		for (int s = 0; s < SAMPLES; s++) {
			usleep((useconds_t)(idles_ms[i] * 1000));
			off_t off = (off_t)(random() % (size / BLOCK)) * BLOCK;
			double t0 = now_us();
			if (pread(fd, block, BLOCK, off) != BLOCK) { perror("read"); return 1; }
			lat[s] = now_us() - t0;
		}
		qsort(lat, SAMPLES, sizeof(*lat), cmp);
		printf("%10.0f %10.1f %10.1f %10.1f\n", idles_ms[i], lat[0], lat[SAMPLES / 2], lat[SAMPLES - 1]);
		fflush(stdout);
	}
	close(fd);
	return 0;
}
