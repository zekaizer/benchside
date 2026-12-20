//! The transport of a NanoKVM-USB: a CH343 serial adapter, used as a USB
//! CDC-ACM device.

use std::io::{self, Read, Write};
use std::time::Duration;

use nusb::MaybeFuture;
use nusb::descriptors::TransferType;
use nusb::io::{EndpointRead, EndpointWrite};
use nusb::transfer::{Bulk, ControlOut, ControlType, Direction, In, Out, Recipient};

use crate::Transport;

/// (class, subclass) of the CDC-ACM control interface.
const CONTROL: (u8, u8) = (0x02, 0x02);
const CLASS_DATA: u8 = 0x0A;
const SET_LINE_CODING: u8 = 0x20;
const SET_CONTROL_LINE_STATE: u8 = 0x22;
/// DTR and RTS on, as an OS serial driver sets them.
const DTR_RTS: u16 = 0x03;
/// 57,600 baud, one stop bit, no parity, eight data bits. The chip of a
/// NanoKVM-USB is set to this speed.
const LINE_CODING: [u8; 7] = [0x00, 0xE1, 0x00, 0x00, 0, 0, 8];
const CONTROL_TIMEOUT: Duration = Duration::from_secs(1);

/// The claimed adapter.
pub struct Ch343 {
    read: EndpointRead<Bulk>,
    write: EndpointWrite<Bulk>,
    /// Keeps the control interface claimed.
    _control: nusb::Interface,
}

impl Ch343 {
    /// USB vendor and product ID.
    pub const USB_ID: (u16, u16) = (0x1A86, 0x55D3);

    /// Take the adapter from its OS driver and set the line up. Fails on
    /// Windows unless WinUSB is bound to it.
    pub fn claim(device: &nusb::Device) -> io::Result<Ch343> {
        let config = device.active_configuration().map_err(io::Error::other)?;
        let find = |what: &str, is: &dyn Fn(u8, u8) -> bool| {
            config
                .interface_alt_settings()
                .find(|a| is(a.class(), a.subclass()))
                .ok_or_else(|| not_found(&format!("no {what} interface")))
        };
        let control = find("serial control", &|class, sub| (class, sub) == CONTROL)?;
        let data = find("serial data", &|class, _| class == CLASS_DATA)?;
        let bulk = |direction: Direction| {
            data.endpoints()
                .find(|e| e.transfer_type() == TransferType::Bulk && e.direction() == direction)
                .ok_or_else(|| not_found(&format!("no bulk {direction:?} endpoint")))
        };
        let (bulk_in, bulk_out) = (bulk(Direction::In)?, bulk(Direction::Out)?);

        let claim = |number| device.detach_and_claim_interface(number).wait();
        let number = control.interface_number();
        let (control, data) = (claim(number)?, claim(data.interface_number())?);
        let request = |request, value, data: &[u8]| {
            control
                .control_out(
                    ControlOut {
                        control_type: ControlType::Class,
                        recipient: Recipient::Interface,
                        request,
                        value,
                        index: u16::from(number),
                        data,
                    },
                    CONTROL_TIMEOUT,
                )
                .wait()
        };
        request(SET_LINE_CODING, 0, &LINE_CODING)?;
        request(SET_CONTROL_LINE_STATE, DTR_RTS, &[])?;
        let read = data.endpoint::<Bulk, In>(bulk_in.address())?;
        let write = data.endpoint::<Bulk, Out>(bulk_out.address())?;
        Ok(Ch343 {
            read: EndpointRead::new(read, bulk_in.max_packet_size()),
            write: EndpointWrite::new(write, bulk_out.max_packet_size()),
            _control: control,
        })
    }
}

fn not_found(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, what)
}

impl Transport for Ch343 {
    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.write.write_all(bytes)?;
        self.write.flush()
    }

    fn receive(&mut self, received: &mut Vec<u8>, timeout: Duration) -> io::Result<()> {
        let mut bytes = [0; 64];
        self.read.set_read_timeout(timeout);
        match self.read.read(&mut bytes) {
            Ok(n) => received.extend(&bytes[..n]),
            Err(e) if e.kind() == io::ErrorKind::TimedOut => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }
}
