# Source

This folder is a copy of `pkg/ui` from <https://github.com/anomalyco/blood>, tag `v0.0.23`, commit `f3fc22cb0beab5bef698feaf274a7d472deb61af`. The license is in `LICENSE`.

Only `blood/shell` and `blood/bench` use it. To update it, copy the folder of the new release, do the changes below again, and set the new tag and commit here.

## Local changes

| File | Change |
| --- | --- |
| `ui_host_abi.h` | `UI_BUTTON_RIGHT` and `UI_BUTTON_MIDDLE`, two flags in the modifier field of a button event. |
| `mac/shell_mac.m` | Sends down, drag and up events of the right and middle button. Upstream sends the left button only. |
| `linux/x11_linux.c` | Sends the X11 buttons 2 and 3 with these flags. |
| `linux/wayland_linux.c` | Sends the Wayland buttons `0x111` and `0x112` with these flags. |
| `*/package.blood` | `abi` comes from the toolchain (`source: .Blood`). Test dependencies, test capabilities, batches and the Windows link settings are removed. |

`LICENSE` is the license file of the Blood repository.

## Left out

- Tests, smoke programs, build scripts and upstream documentation.
- The folders `android`, `examples`, `inbox`, `ios`, `terminal`, `web` and `win`, and `desktop/win`.

The other files are identical to upstream. `blood lint` prints advice for some of them. The advice is not fixed here, so that the copy stays easy to update.
