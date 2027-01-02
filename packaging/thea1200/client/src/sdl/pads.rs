//! Finds the connected gamepads. SDL knows most of them, and the others get a likely mapping.

use super::{Api, Handle};
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char};

/// What the controls must know about a gamepad.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PadModel {
    /// It has a second stick to look around with.
    pub looks: bool,
    /// Its middle buttons read Menu and Home instead of Select and Start.
    pub menu_and_home: bool,
}

impl Default for PadModel {
    fn default() -> Self {
        Self {
            looks: true,
            menu_and_home: false,
        }
    }
}

/// SDL's identifier of a kind of device.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct SdlGuid(pub [u8; 16]);

/// SDL's numbers of the middle buttons.
const BACK: u8 = 4;
const START: u8 = 6;

/// The USB vendor of the gamepad that comes with the console, in an identifier's byte order.
const RETRO_GAMES: [u8; 2] = [0x59, 0x1c];

/// The console's gamepad and most simple ones number the upper, right, lower and left button, then
/// the shoulder buttons.
const SIMPLE: &str = "a:b2,b:b1,x:b3,y:b0,leftshoulder:b4,rightshoulder:b5,leftx:a0,lefty:a1";

/// Gamepads made like the Xbox's have both triggers among their six axes.
const XBOX: &str = "a:b0,b:b1,x:b2,y:b3,leftshoulder:b4,rightshoulder:b5,back:b6,start:b7,\
    leftstick:b9,rightstick:b10,leftx:a0,lefty:a1,lefttrigger:a2,rightx:a3,righty:a4,\
    righttrigger:a5";

/// The mapping a gamepad with these parts is likely to have. None if it is hardly a gamepad.
fn likely_mapping(axes: i32, buttons: i32, hats: i32) -> Option<String> {
    if buttons < 6 || (axes < 2 && hats < 1) {
        return None;
    }
    let mut mapping = vec![if axes >= 6 { XBOX } else { SIMPLE }];
    if axes < 6 {
        mapping.push(if buttons >= 10 {
            "lefttrigger:b6,righttrigger:b7,back:b8,start:b9"
        } else {
            "back:b6,start:b7"
        });
    }
    match axes {
        4 => mapping.push("rightx:a2,righty:a3"),
        5 => mapping.push("rightx:a3,righty:a4"),
        _ => {}
    }
    if hats >= 1 {
        mapping.push("dpup:h0.1,dpright:h0.2,dpdown:h0.4,dpleft:h0.8");
    }
    Some(mapping.join(","))
}

struct Pad {
    controller: Handle,
    model: PadModel,
    /// Something else with a likely mapping could report a stick that is never at rest, so its
    /// sticks count only once a button was pressed.
    proven: bool,
}

/// The open gamepads, by SDL's instance number.
#[derive(Default)]
pub(super) struct Pads {
    open: HashMap<i32, Pad>,
    /// Devices that are no gamepads.
    others: Vec<i32>,
}

impl Pads {
    /// Opens the device at SDL's `index`. Returns its instance number, unless it was seen before
    /// or is no gamepad.
    ///
    /// # Safety
    /// SDL's gamepads are initialized, and this is the main thread.
    pub(super) unsafe fn open(&mut self, api: &Api, index: i32) -> Option<(i32, PadModel)> {
        // SAFETY: as the caller guarantees. Handles are checked before they are used, and the
        // joystick's is closed again. A controller that opens keeps the device open itself.
        unsafe {
            let joystick = (api.SDL_JoystickOpen)(index);
            if joystick.is_null() {
                return None;
            }
            let instance = (api.SDL_JoystickInstanceID)(joystick);
            let seen = self.open.contains_key(&instance) || self.others.contains(&instance);
            let found = if seen || instance < 0 {
                None
            } else {
                self.open_new(api, index, instance, joystick)
            };
            (api.SDL_JoystickClose)(joystick);
            Some((instance, found?))
        }
    }

    /// # Safety
    /// As for [`Self::open`], and `joystick` is the open device at `index`.
    unsafe fn open_new(
        &mut self,
        api: &Api,
        index: i32,
        instance: i32,
        joystick: Handle,
    ) -> Option<PadModel> {
        // SAFETY: as the caller guarantees. SDL's text is copied before it is freed.
        unsafe {
            let mut guid = (api.SDL_JoystickGetDeviceGUID)(index).0;
            // Newer versions of SDL keep a checksum of the name here. Mappings leave it out.
            guid[2..4].fill(0);
            let own = guid[4..6] == RETRO_GAMES;
            let guid: String = guid.iter().map(|byte| format!("{byte:02x}")).collect();
            let parts = [
                api.SDL_JoystickNumAxes,
                api.SDL_JoystickNumButtons,
                api.SDL_JoystickNumHats,
            ];
            let [axes, buttons, hats] = parts.map(|count| count(joystick));
            let name = text((api.SDL_JoystickNameForIndex)(index));

            let known = (api.SDL_IsGameController)(index) != 0;
            if !known && let Some(mapping) = likely_mapping(axes, buttons, hats) {
                let line = CString::new(format!("{guid},Gamepad,{mapping},")).ok()?;
                (api.SDL_GameControllerAddMapping)(line.as_ptr());
            }
            let controller = (api.SDL_GameControllerOpen)(index);
            let mapped = match (known, controller.is_null()) {
                (_, true) => "no gamepad",
                (true, _) => "known to SDL",
                (false, _) => "with a likely mapping",
            };
            println!(
                "gamepads: {name} ({guid}), {axes} axes, {buttons} buttons, {hats} hats: {mapped}"
            );
            if controller.is_null() {
                self.others.push(instance);
                return None;
            }
            let mapping = (api.SDL_GameControllerMapping)(controller);
            let model = PadModel {
                looks: mapping.is_null() || text(mapping).contains("rightx:"),
                menu_and_home: own,
            };
            (api.SDL_free)(mapping.cast());
            let pad = Pad {
                controller,
                model,
                proven: known || own,
            };
            self.open.insert(instance, pad);
            Some(model)
        }
    }

    /// # Safety
    /// SDL is initialized, and this is the main thread.
    pub(super) unsafe fn close(&mut self, api: &Api, instance: i32) {
        if let Some(pad) = self.open.remove(&instance) {
            // SAFETY: as the caller guarantees. The handle was open and is now forgotten.
            unsafe { (api.SDL_GameControllerClose)(pad.controller) };
        }
    }

    /// # Safety
    /// As for [`Self::close`].
    pub(super) unsafe fn close_all(&mut self, api: &Api) {
        for (_, pad) in self.open.drain() {
            // SAFETY: as the caller guarantees. Each handle was open and is now forgotten.
            unsafe { (api.SDL_GameControllerClose)(pad.controller) };
        }
    }

    pub(super) fn models(&self) -> Vec<(i32, PadModel)> {
        self.open
            .iter()
            .map(|(&instance, pad)| (instance, pad.model))
            .collect()
    }

    /// Whether a gamepad's sticks count yet.
    pub(super) fn steers(&self, instance: i32) -> bool {
        self.open.get(&instance).is_none_or(|pad| pad.proven)
    }

    /// The button that went down or up, by what is printed on it.
    pub(super) fn button(&mut self, instance: i32, button: u8, pressed: bool) -> u8 {
        let Some(pad) = self.open.get_mut(&instance) else {
            return button;
        };
        pad.proven |= pressed;
        match button {
            BACK if pad.model.menu_and_home => START,
            START if pad.model.menu_and_home => BACK,
            _ => button,
        }
    }
}

/// # Safety
/// `text` is null or a zero-terminated string.
unsafe fn text(text: *const c_char) -> String {
    if text.is_null() {
        return "nameless".to_owned();
    }
    // SAFETY: as the caller guarantees.
    unsafe { CStr::from_ptr(text) }
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::super::{SDL_INIT_GAMECONTROLLER, SdlEvent, Window};
    use super::*;
    use libloading::Library;
    use std::ptr;

    /// SDL's description of a joystick that a program plays itself.
    #[repr(C)]
    struct Description {
        version: u16,
        kind: u16,
        axes: u16,
        buttons: u16,
        hats: u16,
        vendor: u16,
        product: u16,
        padding: u16,
        masks: [u32; 2],
        name: *const c_char,
        callbacks: [Handle; 7],
    }

    /// A desk without a screen, where gamepads like the console's are plugged in.
    struct Desk {
        window: Window,
        library: Library,
    }

    impl Desk {
        fn open() -> Option<Self> {
            let api = Api::load().ok()?;
            // SAFETY: loads the library that `api` uses already, which is initialized once.
            let library = unsafe {
                if (api.SDL_Init)(SDL_INIT_GAMECONTROLLER) != 0 {
                    return None;
                }
                Library::new("libSDL2-2.0.so.0").ok()?
            };
            let window = Window {
                api,
                handle: ptr::null_mut(),
                context: ptr::null_mut(),
                audio_device: 0,
                pads: Pads::default(),
                driver: String::new(),
                size: [0, 0],
                swap_interval: 0,
            };
            Some(Self { window, library })
        }

        /// Plugs one in. Returns its handle and instance number.
        fn plug_in(&self, vendor: u16) -> Option<(Handle, i32)> {
            type Attach = unsafe extern "C" fn(*const Description) -> i32;
            let description = Description {
                version: 1,
                kind: 0,
                axes: 2,
                buttons: 8,
                hats: 0,
                vendor,
                product: 0x26,
                padding: 0,
                masks: [0; 2],
                name: c"Gamepad of a test".as_ptr(),
                callbacks: [ptr::null_mut(); 7],
            };
            // SAFETY: SDL copies the description, which has the layout of its first version.
            unsafe {
                let attach = self.library.get::<Attach>(b"SDL_JoystickAttachVirtualEx");
                let joystick = (self.window.api.SDL_JoystickOpen)(attach.ok()?(&description));
                let instance = (self.window.api.SDL_JoystickInstanceID)(joystick);
                (!joystick.is_null()).then_some((joystick, instance))
            }
        }

        fn push(&self, joystick: Handle, axis: i32, value: i16) {
            type Push = unsafe extern "C" fn(Handle, i32, i16) -> i32;
            // SAFETY: the joystick is open and one of ours.
            unsafe {
                let push = self.library.get::<Push>(b"SDL_JoystickSetVirtualAxis");
                push.unwrap()(joystick, axis, value);
            }
        }

        fn press(&self, joystick: Handle, button: i32) {
            type Press = unsafe extern "C" fn(Handle, i32, u8) -> i32;
            // SAFETY: the joystick is open and one of ours.
            unsafe {
                let press = self.library.get::<Press>(b"SDL_JoystickSetVirtualButton");
                press.unwrap()(joystick, button, 1);
            }
        }

        /// What the game hears of one gamepad.
        fn events_of(&mut self, instance: i32) -> Vec<SdlEvent> {
            let mut events = Vec::new();
            self.window.poll_events(&mut events);
            events.retain(|event| match *event {
                SdlEvent::ControllerAdded { instance_id, .. }
                | SdlEvent::ControllerAxis { instance_id, .. }
                | SdlEvent::ControllerButton { instance_id, .. } => instance_id == instance,
                _ => false,
            });
            events
        }
    }

    #[test]
    fn gamepads_sdl_does_not_know_play_too() {
        let plugged = Desk::open().and_then(|desk| {
            let pads = (desk.plug_in(0x1c59)?, desk.plug_in(0x1234)?);
            Some((desk, pads))
        });
        let Some((mut desk, ((own, own_id), (strange, strange_id)))) = plugged else {
            eprintln!("skipped: needs SDL2 2.24 or later, which can play a gamepad itself");
            return;
        };
        let added = |instance_id, menu_and_home| SdlEvent::ControllerAdded {
            instance_id,
            model: PadModel {
                looks: false,
                menu_and_home,
            },
        };
        let pushed = |instance_id| SdlEvent::ControllerAxis {
            instance_id,
            axis: 1,
            value: -1.0,
        };
        let pressed = |instance_id, button| SdlEvent::ControllerButton {
            instance_id,
            button,
            pressed: true,
        };

        assert_eq!(desk.events_of(own_id), [added(own_id, true)]);
        desk.push(own, 1, i16::MIN);
        // SDL may first say that the axis was at rest.
        assert_eq!(desk.events_of(own_id).last(), Some(&pushed(own_id)));
        // B, then the buttons that read Menu and Home.
        for (number, button) in [(1, 1), (6, START), (7, BACK)] {
            desk.press(own, number);
            assert_eq!(desk.events_of(own_id), [pressed(own_id, button)]);
        }

        // It may be no gamepad at all until somebody presses a button.
        let models = desk.window.gamepads();
        assert!(models.contains(&(
            strange_id,
            PadModel {
                looks: false,
                menu_and_home: false
            }
        )));
        desk.push(strange, 0, i16::MAX);
        assert_eq!(desk.events_of(strange_id), []);
        desk.press(strange, 6);
        assert_eq!(desk.events_of(strange_id), [pressed(strange_id, BACK)]);
        desk.push(strange, 1, i16::MIN);
        assert_eq!(desk.events_of(strange_id).last(), Some(&pushed(strange_id)));
    }

    #[test]
    fn strange_gamepads_get_a_likely_mapping() {
        let mapping = |axes, buttons, hats| likely_mapping(axes, buttons, hats).unwrap();
        // What SDL's public list says of the console's own gamepad.
        assert_eq!(mapping(2, 8, 0), format!("{SIMPLE},back:b6,start:b7"));
        let two_sticks = mapping(4, 12, 1);
        for part in [
            "a:b2",
            "righttrigger:b7",
            "start:b9",
            "rightx:a2",
            "dpup:h0.1",
        ] {
            assert!(two_sticks.split(',').any(|known| known == part), "{part}");
        }
        assert!(mapping(5, 12, 1).contains("rightx:a3,righty:a4"));
        // A trigger at rest must not turn the player around.
        let xbox = mapping(6, 11, 1);
        assert!(xbox.contains("lefttrigger:a2,rightx:a3"));
        assert!(xbox.contains("a:b0,b:b1") && !xbox.contains("b8"));
    }

    #[test]
    fn other_devices_are_no_gamepads() {
        // A mouse or a keyboard with a spare axis, and a plain switch box.
        for (axes, buttons, hats) in [(3, 5, 0), (1, 12, 0), (0, 0, 0), (0, 3, 1)] {
            assert_eq!(likely_mapping(axes, buttons, hats), None);
        }
    }
}
