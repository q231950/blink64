# blink64

An 8x8 LED matrix driven by an ATmega168, plus a host program that tells it what to show.

## Layout

```
blink64/
├── firmware/    ATmega168 firmware (no_std, nightly-2021-01-07, avr-atmega168.json target)
└── navigator/   Host program (std Rust, serialport) that sends 8x8 bitmaps over serial
```

The two parts are separate Cargo projects on purpose, not a Cargo workspace: they need
different toolchains and targets. `firmware/rust-toolchain` and `firmware/.cargo/config.toml`
only apply when you run cargo inside `firmware/`. Each directory has its own `Cargo.toml`
and `Cargo.lock`.

## Firmware

See [firmware/README.md](firmware/README.md) for prerequisites, fuses, clock speed and
chip interrogation. In short:

```
cd firmware
cargo build
avrdude -p m168 -c avrispmkII -U flash:w:target/avr-atmega168/debug/avr-atmega168.elf
```

The `target/` path is relative to `firmware/`. The firmware listens on the USART at 57600 baud
and shows each 8 received bytes as one 8x8 frame.

## Navigator

```
cd navigator
cargo run
```

On Linux the `serialport` crate needs libudev (`sudo apt-get install libudev-dev pkg-config`).

Navigator lists the available serial ports, then opens `/dev/ttyUSB0` at 57600 baud. Type a
letter and press Enter to send its 8x8 bitmap to the board. Known inputs: `a` to `g`,
`1` to `5`, `hi` and `:)`. Any other input sends a blank frame.
