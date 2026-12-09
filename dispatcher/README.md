# Starfish dispatcher (ATmega168)

Proof of concept: one joystick steers two servos. This ATmega168 is the I2C
dispatcher of the starfish bus (hardware TWI) and talks to the PC over its
hardware UART. Plan, decisions and wiring: [navigator64](../../navigator64/README.md).

It lives in blink64 next to `firmware/` (the 8x8 LED matrix) because it uses the
same chip, toolchain pin and target file. It is a separate Cargo project like
`firmware/` and `navigator/`: run every command below from this `dispatcher/`
directory.

**Nothing here has run on real hardware.** It builds; that is all that is checked.

## What it does

Every 10 ms:

1. Reads the joystick node (`0x10`): 3 bytes, status, X, Y.
2. Skips the sample unless the status says READY and not BUSY. ERROR is reported once on the UART.
3. Smooths each axis (exponential average, one quarter of the new difference per sample).
4. Maps X to servo node 1 (`0x20`) and Y to servo node 2 (`0x21`), with a dead zone of +-6 around the middle (snaps to 128). `INVERT_X` / `INVERT_Y` turn an axis around.
5. Sends `0x01 SET angle` to a servo only if the angle moved by 2 or more from the last one sent (end stops and the middle are always reached exactly), then reads its 2-byte reply and checks READY and ERROR. BUSY (still moving) is normal and ignored.
6. A node that does not answer is reported once; the command is repeated with the next sample.

The watchdog (500 ms) resets the chip if the bus hangs: the HAL's I2C has no timeout.

The I2C pull-ups are external and go to the node supply, so the internal pull-ups of the
ATmega168 are not enabled (see ../../navigator64/power.md). Bus speed 100 kHz.

## UART to the PC

PD1 (TX) and PD0 (RX) go to the USB-serial chip. 38400 baud, 8N1 (57600 is 3.5 % off at 8 MHz,
38400 is 0.2 % off). RX is not used yet. Example output:

```
starfish dispatcher up
joystick 16: online
servo 32: online
stick 128 131 -> servo 128 128
stick 160 131 -> servo 160 128
servo 33: no answer
```

Addresses are printed in decimal (16 = 0x10, 32 = 0x20, 33 = 0x21). Read it with
`picocom -b 38400 /dev/ttyUSB0` (leave with Ctrl-A Ctrl-X).

## Build

Toolchain: `rust-toolchain` pins nightly-2021-01-07 with `rust-src` (rustup installs it on the
first build); you need avr-gcc and avr-libc. See
[../../navigator64/docs/INSTALL-debian.md](../../navigator64/docs/INSTALL-debian.md).

```
cargo build
cargo build --release
```

`[profile.dev]` has `opt-level = "s"`: with the default debug settings the existing
`firmware/` does not fit the 16 KB of flash with avr-gcc 5.4 (it overflows by about 19 KB),
only `--release` links. The dispatcher is about 2.8 KB.

Output: `target/avr-atmega168/debug/dispatcher.elf` (or `release/`).

Intel hex, for copying to another machine:
`avr-objcopy -O ihex -R .eeprom target/avr-atmega168/debug/dispatcher.elf dispatcher.hex`

## Clock and fuses

The firmware assumes 8 MHz (`MHz8` in the code, UART and I2C divisors depend on it).
The ATmega168 ships with the 8 MHz internal oscillator and CKDIV8 programmed, so it runs
at 1 MHz. Clear CKDIV8:

`avrdude -p m168 -c avrispmkII -U lfuse:w:0xe2:m`

Read the fuses first: `avrdude -p m168 -c avrispmkII -U lfuse:r:-:h -U hfuse:r:-:h -U efuse:r:-:h`.
Do not touch the high and extended fuse (they hold SPIEN, WDTON, brown-out and boot settings;
WDTON must stay unprogrammed, the code starts the watchdog itself).

## Flash

```
avrdude -p m168 -c avrispmkII -U lfuse:w:0xe2:m
avrdude -p m168 -c avrispmkII -U flash:w:target/avr-atmega168/debug/dispatcher.elf
```

If avrdude cannot read the ELF, use the hex file with `-U flash:w:dispatcher.hex:i`.
The ATmega168 signature is 0x1E9406; an ATmega168P (0x1E940B) needs `-p m168p`.

## Chip interrogation

`avrdude -p m168 -c avrispmkII -U lfuse:r:-:i`

`avrdude -p m168 -c avrispmkII` alone prints the device signature.

## Not verified

- No hardware or emulator was available, so I2C, UART and watchdog behaviour were never run.
- The smoothing, dead zone and send-only-when-moved logic was run on a PC (copied into a
  stand-alone program): with a noisy stick at rest it sends only the first value, a move to
  250 gives a short series of steps ending at 249.
- Voltage levels: the dispatcher runs at 5 V, the bus pull-ups are at the node supply (3.6 to 4.5 V).
  That is an open point in power.md.
