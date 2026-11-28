# Third-party notices

Pointeur is licensed under the Apache License 2.0 (see `LICENSE`). It is its own
program, written in Rust for GNOME; it is not a fork or a port. Some of its knowledge of
presenter hardware is derived from the reverse engineering in the project below. The
files concerned name what they derive and carry that project's copyright notice.

## Projecteur

- Source: https://github.com/gbin/Projecteur (originally https://github.com/jahnf/Projecteur)
- Reference revision: `5a174f6790f82abda3360916940b66060cc2358b` (branch `develop`)
- Derived from it:
  - `crates/pointeur-device/src/models.rs`: presenter USB/Bluetooth IDs, and which
    models leak motion after slide keys (`devices.conf`)
  - `crates/pointeur-device/src/spot.rs`: the motion rules and timings for showing and
    hiding the pointer (`src/spotlight.cc`)
  - `crates/pointeur-device/src/hidpp/message.rs`, `.../hidpp/spotlight.rs`: HID++
    message framing, the receiver notification setup and message details
    (`src/hidpp.{h,cc}`, `src/device-hidpp.cc`)

```
Copyright 2018-2021, Jahn Fuchs

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and
associated documentation files (the "Software"), to deal in the Software without restriction,
including without limitation the rights to use, copy, modify, merge, publish, distribute,
sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or
substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED,
INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE
AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
```

## Acknowledgements (no code included)

- **Solaar** (https://github.com/pwr-Solaar/Solaar, GPL-2.0): its documentation and its
  `solaar show` output informed Pointeur's use of HID++ (the software IDs other programs
  use, the firmware version format, the Spotlight's feature list). Facts only; no Solaar
  code is included, which keeps its GPL out of Pointeur.
