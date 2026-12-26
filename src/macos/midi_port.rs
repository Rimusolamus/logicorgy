use crate::shared::reply::{object, Object};
use core_foundation::base::TCFType;
use core_foundation::string::{CFString, CFStringRef};
use serde_json::json;
use std::ffi::{c_ulong, c_void};
use std::sync::{Mutex, MutexGuard, PoisonError};

pub const PORT_NAME: &str = "logicorgy";

#[link(name = "CoreMIDI", kind = "framework")]
extern "C" {
    static kMIDIPropertyDisplayName: CFStringRef;
    fn MIDIClientCreate(
        name: CFStringRef,
        notify: *const c_void,
        context: *mut c_void,
        out: *mut u32,
    ) -> i32;
    fn MIDISourceCreateWithProtocol(
        client: u32,
        name: CFStringRef,
        protocol: i32,
        out: *mut u32,
    ) -> i32;
    fn MIDIPacketListInit(list: *mut c_void) -> *mut c_void;
    fn MIDIPacketListAdd(
        list: *mut c_void,
        list_size: c_ulong,
        packet: *mut c_void,
        time: u64,
        count: c_ulong,
        data: *const u8,
    ) -> *mut c_void;
    fn MIDIReceived(source: u32, list: *const c_void) -> i32;
    fn MIDIGetNumberOfSources() -> c_ulong;
    fn MIDIGetSource(index: c_ulong) -> u32;
    fn MIDIGetNumberOfDestinations() -> c_ulong;
    fn MIDIGetDestination(index: c_ulong) -> u32;
    fn MIDIObjectGetStringProperty(
        object: u32,
        property: CFStringRef,
        out: *mut CFStringRef,
    ) -> i32;
}

/// The port lives as long as the server. 0 = not created yet.
#[derive(Default)]
pub struct MidiPort {
    client: u32,
    pub source: u32,
}

static PORT: Mutex<MidiPort> = Mutex::new(MidiPort {
    client: 0,
    source: 0,
});

pub fn port() -> MutexGuard<'static, MidiPort> {
    PORT.lock().unwrap_or_else(PoisonError::into_inner)
}

impl MidiPort {
    pub fn ensure(&mut self) -> Result<(), String> {
        const PROTOCOL_1_0: i32 = 1;
        if self.source != 0 {
            return Ok(());
        }
        let name = CFString::new(PORT_NAME);
        let name = name.as_concrete_TypeRef();
        unsafe {
            let status = MIDIClientCreate(
                name,
                std::ptr::null(),
                std::ptr::null_mut(),
                &mut self.client,
            );
            if status != 0 {
                return Err(format!(
                    "the MIDI client could not be created (CoreMIDI error {status})"
                ));
            }
            let status =
                MIDISourceCreateWithProtocol(self.client, name, PROTOCOL_1_0, &mut self.source);
            if status != 0 {
                self.source = 0;
                return Err(format!(
                    "the virtual MIDI port could not be created (CoreMIDI error {status})"
                ));
            }
        }
        Ok(())
    }

    /// Sends one message (1 to 3 bytes, or a whole SysEx) now.
    fn send(&self, bytes: &[u8]) -> i32 {
        if self.source == 0 || bytes.is_empty() {
            return -1;
        }
        packet_list(bytes).map_or(-1, |list| unsafe {
            MIDIReceived(self.source, list.as_ptr().cast())
        })
    }
}

/// The old byte packet list suits everything, SysEx included; CoreMIDI translates it for the receivers.
fn packet_list(bytes: &[u8]) -> Option<Vec<u64>> {
    const EMPTY_LIST: usize = 4 + 8 + 2 + 256 + 2;
    let mut buffer = vec![0u64; (EMPTY_LIST + bytes.len() + 64).div_ceil(8)];
    let capacity = (buffer.len() * 8) as c_ulong;
    let list: *mut c_void = buffer.as_mut_ptr().cast();
    let added = unsafe {
        let packet = MIDIPacketListInit(list);
        let count = bytes.len() as c_ulong;
        MIDIPacketListAdd(list, capacity, packet, 0, count, bytes.as_ptr())
    };
    (!added.is_null()).then_some(buffer)
}

pub fn send(bytes: &[u8]) {
    port().send(bytes);
}

fn endpoint_name(endpoint: u32) -> String {
    let mut name: CFStringRef = std::ptr::null();
    unsafe {
        let status = MIDIObjectGetStringProperty(endpoint, kMIDIPropertyDisplayName, &mut name);
        if status != 0 || name.is_null() {
            return "?".into();
        }
        CFString::wrap_under_create_rule(name).to_string()
    }
}

pub fn midi_ports() -> Object {
    let (sources, destinations): (Vec<String>, Vec<String>) = unsafe {
        (
            (0..MIDIGetNumberOfSources())
                .map(|i| endpoint_name(MIDIGetSource(i)))
                .collect(),
            (0..MIDIGetNumberOfDestinations())
                .map(|i| endpoint_name(MIDIGetDestination(i)))
                .collect(),
        )
    };
    object(json!({
        "sources": sources, "destinations": destinations, "our_port": PORT_NAME, "our_port_open": port().source != 0,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_one_packet() {
        let sysex: Vec<u8> = [vec![0xF0], vec![1; 510], vec![0xF7]].concat();
        for message in [&[0x90, 60, 100][..], &sysex] {
            let list: Vec<u8> = packet_list(message)
                .unwrap()
                .iter()
                .flat_map(|w| w.to_ne_bytes())
                .collect();
            assert_eq!(list[..4], 1u32.to_ne_bytes());
            assert_eq!(list[12..14], (message.len() as u16).to_ne_bytes());
            assert_eq!(&list[14..14 + message.len()], message);
        }
    }
}
