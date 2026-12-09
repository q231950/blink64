//! Starfish dispatcher (ATmega168): one joystick node steers two servo nodes.
//!
//! The dispatcher is the I2C dispatcher (hardware TWI, SDA PC4, SCL PC5, 100 kHz).
//! Loop: poll the joystick node (3 bytes: status, X, Y), smooth both axes a
//! little, map X to servo node 1 and Y to servo node 2 and send
//! `0x01 SET angle` to a servo only when its value moved.
//!
//! The USART (PD0 RX, PD1 TX, 38400 baud 8N1) prints status lines to the PC.
//! Nothing is read from it yet.
//!
//! Needs the 8 MHz internal oscillator (lfuse 0xE2), see README.md.

#![no_std]
#![no_main]

extern crate panic_halt;

use atmega168_hal::clock::MHz8;
use atmega168_hal::delay::Delay;
use atmega168_hal::i2c::{I2cFloating, I2cMaster};
use atmega168_hal::pac::Peripherals;
use atmega168_hal::prelude::*;
use atmega168_hal::usart::{BaudrateExt, Usart};
use ufmt::uwriteln;

// Node addresses (7 bit). They must match the EEPROM images of the nodes,
// see navigator64/README.md.
const JOYSTICK: u8 = 0x10;
const SERVO_1: u8 = 0x20; // follows X
const SERVO_2: u8 = 0x21; // follows Y

// Commands and status bits, see navigator64/README.md.
const CMD_SET: u8 = 0x01;
const STATUS_READY: u8 = 1 << 0;
const STATUS_BUSY: u8 = 1 << 1;
const STATUS_ERROR: u8 = 1 << 2;

const I2C_SPEED: u32 = 100_000;
const POLL_DELAY_MS: u8 = 10;

/// Joystick values this close to the middle count as the middle.
const DEAD_ZONE: u8 = 6;
const CENTER: u8 = 128;
/// A servo gets a new angle only when it differs by at least this much from
/// the last one sent.
const MIN_STEP: u8 = 2;
/// Set to true to turn an axis around.
const INVERT_X: bool = false;
const INVERT_Y: bool = false;

// WDTCSR
const WDCE: u8 = 1 << 4;
const WDE: u8 = 1 << 3;
const WDP_500MS: u8 = 0b101; // WDP2 | WDP0

/// Smoothing filter: exponential average, new = old + (sample - old) / 4,
/// kept with 4 fraction bits so small steps are not lost.
struct Smoother {
    value: u16,
    primed: bool,
}

impl Smoother {
    const fn new() -> Smoother {
        Smoother { value: 0, primed: false }
    }

    fn update(&mut self, sample: u8) -> u8 {
        let target = (sample as i16) << 4;
        if !self.primed {
            self.value = target as u16;
            self.primed = true;
        } else {
            let old = self.value as i16;
            self.value = (old + (target - old) / 4) as u16;
        }
        ((self.value + 8) >> 4).min(255) as u8
    }

    fn reset(&mut self) {
        self.primed = false;
    }
}

/// One servo output: remembers what was sent last and the state of the link.
struct ServoOut {
    address: u8,
    last_sent: Option<u8>,
    link: Link,
}

fn map_axis(value: u8, invert: bool) -> u8 {
    let v = if invert { 255 - value } else { value };
    let low = CENTER - DEAD_ZONE;
    let high = CENTER + DEAD_ZONE;
    if v >= low && v <= high {
        CENTER
    } else {
        v
    }
}

fn moved(last: Option<u8>, now: u8) -> bool {
    match last {
        None => true,
        Some(l) => {
            let d = if now > l { now - l } else { l - now };
            // always allow the end stops and the middle to be reached exactly
            d >= MIN_STEP || (d != 0 && (now == 0 || now == 255 || now == CENTER))
        }
    }
}

type Bus = I2cMaster<MHz8, I2cFloating>;

#[derive(Clone, Copy, PartialEq)]
enum SendError {
    Bus,
    Node,
}

/// Link state of a node, to print only changes.
#[derive(Clone, Copy, PartialEq)]
enum Link {
    Unknown,
    Up,
    Down,
    Refused,
}

fn watchdog_start(dp: &Peripherals) {
    // A WDT reset leaves the watchdog running; clear the flag and restart it.
    dp.CPU.mcusr.write(|w| unsafe { w.bits(0) });
    dp.WDT.wdtcsr.write(|w| unsafe { w.bits(WDCE | WDE) });
    dp.WDT.wdtcsr.write(|w| unsafe { w.bits(WDE | WDP_500MS) });
}

fn watchdog_kick() {
    avr_device::asm::wdr();
}

#[atmega168_hal::entry]
fn main() -> ! {
    let dp = Peripherals::take().unwrap();
    watchdog_start(&dp);

    let mut port_c = dp.PORTC.split();
    let mut port_d = dp.PORTD.split();

    let mut serial = Usart::new(
        dp.USART0,
        port_d.pd0,
        port_d.pd1.into_output(&mut port_d.ddr),
        38400_u32.into_baudrate::<MHz8>(),
    );

    // The pull-ups are fitted once per bus and go to the node supply, not to
    // the 5 V of the dispatcher, so the internal pull-ups stay off.
    let mut i2c = I2cMaster::<MHz8, _>::new_with_external_pullup(
        dp.TWI,
        port_c.pc4.into_floating_input(&mut port_c.ddr),
        port_c.pc5.into_floating_input(&mut port_c.ddr),
        I2C_SPEED,
    );

    let mut delay = Delay::<MHz8>::new();

    let _ = uwriteln!(&mut serial, "starfish dispatcher up\r");

    let mut joystick_link = Link::Unknown;
    let mut filter_x = Smoother::new();
    let mut filter_y = Smoother::new();
    let mut servos = [
        ServoOut { address: SERVO_1, last_sent: None, link: Link::Unknown },
        ServoOut { address: SERVO_2, last_sent: None, link: Link::Unknown },
    ];
    let mut poll_error_reported = false;

    loop {
        watchdog_kick();
        delay.delay_ms(POLL_DELAY_MS);

        // 1. poll the joystick node
        let mut reply = [0u8; 3];
        if i2c.read(JOYSTICK, &mut reply).is_err() {
            if joystick_link != Link::Down {
                let _ = uwriteln!(&mut serial, "joystick {}: no answer\r", JOYSTICK);
                joystick_link = Link::Down;
            }
            filter_x.reset();
            filter_y.reset();
            continue;
        }
        if joystick_link != Link::Up {
            let _ = uwriteln!(&mut serial, "joystick {}: online\r", JOYSTICK);
            joystick_link = Link::Up;
        }

        // 2. respect the status byte
        let state = reply[0];
        if state & STATUS_ERROR != 0 {
            if !poll_error_reported {
                let _ = uwriteln!(&mut serial, "joystick: node reports error\r");
                poll_error_reported = true;
            }
        } else {
            poll_error_reported = false;
        }
        if state & STATUS_READY == 0 || state & STATUS_BUSY != 0 {
            continue; // no valid values yet
        }

        // 3. smooth, map, send what moved
        let x = filter_x.update(reply[1]);
        let y = filter_y.update(reply[2]);
        let angles = [map_axis(x, INVERT_X), map_axis(y, INVERT_Y)];

        let mut sent = false;
        for (servo, &angle) in servos.iter_mut().zip(angles.iter()) {
            if !moved(servo.last_sent, angle) {
                continue;
            }
            match send_angle(&mut i2c, servo.address, angle) {
                Ok(()) => {
                    servo.last_sent = Some(angle);
                    sent = true;
                    if servo.link != Link::Up {
                        let _ = uwriteln!(&mut serial, "servo {}: online\r", servo.address);
                        servo.link = Link::Up;
                    }
                }
                Err(e) => {
                    // try again with the next sample
                    servo.last_sent = None;
                    let link = if e == SendError::Bus { Link::Down } else { Link::Refused };
                    if servo.link != link {
                        if e == SendError::Bus {
                            let _ = uwriteln!(&mut serial, "servo {}: no answer\r", servo.address);
                        } else {
                            let _ = uwriteln!(&mut serial, "servo {}: command refused\r", servo.address);
                        }
                        servo.link = link;
                    }
                }
            }
        }
        if sent {
            let _ = uwriteln!(
                &mut serial,
                "stick {} {} -> servo {} {}\r",
                x,
                y,
                servos[0].last_sent.unwrap_or(0),
                servos[1].last_sent.unwrap_or(0)
            );
        }
    }
}

/// Send `SET angle` and look at the servo node's status afterwards.
fn send_angle(i2c: &mut Bus, address: u8, angle: u8) -> Result<(), SendError> {
    i2c.write(address, &[CMD_SET, angle])
        .map_err(|_| SendError::Bus)?;
    // Reply: status, current angle. The node may be BUSY (still moving);
    // that is normal. ERROR means it did not understand the command.
    let mut reply = [0u8; 2];
    i2c.read(address, &mut reply).map_err(|_| SendError::Bus)?;
    if reply[0] & STATUS_READY == 0 || reply[0] & STATUS_ERROR != 0 {
        return Err(SendError::Node);
    }
    Ok(())
}
