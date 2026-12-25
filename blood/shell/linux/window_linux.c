#include "window_abi.h"

uint64_t blood_shell_window_state(uint64_t host) {
    (void)host;
    return 0;
}

void blood_shell_maximize(uint64_t host) { (void)host; }

void blood_shell_keep_visible(uint64_t host) { (void)host; }

void blood_shell_click(uint64_t host, uint32_t button, float x, float y) {
    (void)host; (void)button; (void)x; (void)y;
}
