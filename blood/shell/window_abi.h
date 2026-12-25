#pragma once
#include <stdint.h>

#define SHELL_WINDOW_MAXIMIZED   (1ull << 0)
#define SHELL_WINDOW_FULL_SCREEN (1ull << 1)

uint64_t blood_shell_window_state(uint64_t host);
void     blood_shell_maximize(uint64_t host);
void     blood_shell_keep_visible(uint64_t host);
void     blood_shell_click(uint64_t host, uint32_t button, float x, float y);
