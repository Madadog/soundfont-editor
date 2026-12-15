//! MIDI input: notes from a keyboard or any other MIDI source.
//!
//! On the desktop every input port is listened to, including ones plugged
//! in later. In the browser the user has to allow it first.

use std::sync::mpsc::{Receiver, Sender, channel};

pub enum MidiEvent {
    /// A channel message: status byte and two data bytes.
    Message([u8; 3]),
    /// The names of the inputs listened to.
    Ports(Vec<String>),
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MidiState {
    Off,
    On,
}

pub struct MidiIn {
    sender: Sender<MidiEvent>,
    receiver: Receiver<MidiEvent>,
    pub state: MidiState,
    pub ports: Vec<String>,
    pub error: Option<String>,
}

impl Default for MidiIn {
    fn default() -> Self {
        let (sender, receiver) = channel();
        Self {
            sender,
            receiver,
            state: MidiState::Off,
            ports: Vec::new(),
            error: None,
        }
    }
}

impl MidiIn {
    /// Browsers ask the user before letting a page see MIDI devices, so
    /// there it only starts on request.
    pub const ASKS_FIRST: bool = cfg!(target_arch = "wasm32");

    /// Start listening. Does nothing if that has been done already.
    pub fn start(&mut self, ctx: &egui::Context) {
        if self.state == MidiState::On {
            return;
        }
        self.state = MidiState::On;
        self.error = None;
        backend::start(self.sender.clone(), ctx.clone());
    }

    /// The messages that came in since the last call.
    pub fn poll(&mut self) -> Vec<[u8; 3]> {
        let mut messages = Vec::new();
        while let Ok(event) = self.receiver.try_recv() {
            match event {
                MidiEvent::Message(message) => messages.push(message),
                MidiEvent::Ports(ports) => self.ports = ports,
                MidiEvent::Error(error) => {
                    self.error = Some(error);
                    self.state = MidiState::Off;
                }
            }
        }
        messages
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod backend {
    use std::collections::HashMap;
    use std::sync::mpsc::Sender;
    use std::time::Duration;

    use midir::{Ignore, MidiInput, MidiInputConnection};

    use super::MidiEvent;

    const CLIENT: &str = "SoundFont Editor";

    pub fn start(sender: Sender<MidiEvent>, ctx: egui::Context) {
        let spawned = std::thread::Builder::new()
            .name("midi".to_owned())
            .spawn(move || watch(&sender, &ctx));
        if let Err(err) = spawned {
            log::warn!("No MIDI input: {err}");
        }
    }

    /// Connect to every input port there is, and keep looking for new ones.
    fn watch(sender: &Sender<MidiEvent>, ctx: &egui::Context) {
        let scanner = match MidiInput::new(CLIENT) {
            Ok(scanner) => scanner,
            Err(err) => {
                log::warn!("No MIDI input: {err}");
                let _ignored = sender.send(MidiEvent::Error(err.to_string()));
                return;
            }
        };
        let mut connections: HashMap<String, (String, MidiInputConnection<()>)> = HashMap::new();
        let mut reported: Option<Vec<String>> = None;
        loop {
            let ports = scanner.ports();
            connections.retain(|id, _| ports.iter().any(|port| port.id() == *id));
            for port in &ports {
                let id = port.id();
                if connections.contains_key(&id) {
                    continue;
                }
                let name = scanner
                    .port_name(port)
                    .unwrap_or_else(|_| "MIDI input".to_owned());
                let Ok(mut input) = MidiInput::new(CLIENT) else {
                    continue;
                };
                input.ignore(Ignore::All);
                let (sender, ctx) = (sender.clone(), ctx.clone());
                let connection = input.connect(
                    port,
                    "input",
                    move |_time, message, ()| {
                        if let Some(status) = message.first().filter(|status| **status >= 0x80) {
                            let data = |index: usize| message.get(index).copied().unwrap_or(0);
                            let message = [*status, data(1), data(2)];
                            if sender.send(MidiEvent::Message(message)).is_ok() {
                                ctx.request_repaint();
                            }
                        }
                    },
                    (),
                );
                match connection {
                    Ok(connection) => {
                        connections.insert(id, (name, connection));
                    }
                    Err(err) => log::warn!("Cannot listen to MIDI input {name}: {err}"),
                }
            }

            let mut names: Vec<String> =
                connections.values().map(|(name, _)| name.clone()).collect();
            names.sort();
            if reported.as_ref() != Some(&names) {
                if sender.send(MidiEvent::Ports(names.clone())).is_err() {
                    // The app is gone.
                    return;
                }
                ctx.request_repaint();
                reported = Some(names);
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod backend {
    use std::sync::mpsc::Sender;

    use js_sys::{Function, Reflect};
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::{JsCast as _, JsValue};

    use super::MidiEvent;

    fn get(object: &JsValue, key: &str) -> JsValue {
        Reflect::get(object, &key.into()).unwrap_or(JsValue::UNDEFINED)
    }

    pub fn start(sender: Sender<MidiEvent>, ctx: egui::Context) {
        let fail = |sender: &Sender<MidiEvent>, message: &str| {
            let _ignored = sender.send(MidiEvent::Error(message.to_owned()));
        };
        let navigator: JsValue = match web_sys::window() {
            Some(window) => get(&window, "navigator"),
            None => return,
        };
        let request = get(&navigator, "requestMIDIAccess");
        let Some(request) = request.dyn_ref::<Function>() else {
            fail(&sender, "this browser has no Web MIDI");
            return;
        };
        let Ok(promise) = request.call0(&navigator) else {
            fail(&sender, "the browser refused MIDI access");
            return;
        };
        let promise: js_sys::Promise = promise.unchecked_into();
        wasm_bindgen_futures::spawn_local(async move {
            let Ok(access) = wasm_bindgen_futures::JsFuture::from(promise).await else {
                fail(&sender, "MIDI access was not allowed");
                ctx.request_repaint();
                return;
            };

            // One handler for the messages of every input.
            let on_message = {
                let (sender, ctx) = (sender.clone(), ctx.clone());
                Closure::<dyn FnMut(JsValue)>::new(move |event: JsValue| {
                    let bytes = js_sys::Uint8Array::new(&get(&event, "data")).to_vec();
                    if let Some(status) = bytes.first().filter(|status| **status >= 0x80) {
                        let data = |index: usize| bytes.get(index).copied().unwrap_or(0);
                        let message = [*status, data(1), data(2)];
                        if sender.send(MidiEvent::Message(message)).is_ok() {
                            ctx.request_repaint();
                        }
                    }
                })
                .into_js_value()
            };

            // Listen to every input there is, now and whenever one is
            // plugged in or pulled out.
            let attach = {
                let access = access.clone();
                move || {
                    let names = js_sys::Array::new();
                    let inputs = get(&access, "inputs");
                    let each = {
                        let (names, on_message) = (names.clone(), on_message.clone());
                        Closure::<dyn FnMut(JsValue)>::new(move |input: JsValue| {
                            let _ignored =
                                Reflect::set(&input, &"onmidimessage".into(), &on_message);
                            if get(&input, "state").as_string().as_deref() != Some("disconnected") {
                                names.push(&get(&input, "name"));
                            }
                        })
                    };
                    if let Some(for_each) = get(&inputs, "forEach").dyn_ref::<Function>() {
                        let _ignored = for_each.call1(&inputs, each.as_ref());
                    }
                    let mut names: Vec<String> =
                        names.iter().filter_map(|name| name.as_string()).collect();
                    names.sort();
                    let _ignored = sender.send(MidiEvent::Ports(names));
                    ctx.request_repaint();
                }
            };
            attach();
            let on_change = Closure::<dyn FnMut(JsValue)>::new(move |_event: JsValue| attach());
            let _ignored =
                Reflect::set(&access, &"onstatechange".into(), &on_change.into_js_value());
        });
    }
}
