//! The connected list is independent of support for model-specific commands.
//! Container IDs group collections for one scan. They never leave this module.
use super::*;
use crate::look::LightId;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peripheral {
    pub name: String,
    pub kind: &'static str,
    /// Zero opens Windows settings. Other values select an existing control.
    pub control: i32,
}

type Container = [u8; 16];

fn container(set: HDEVINFO, node: &SP_DEVINFO_DATA) -> Option<Container> {
    let mut id = [0u8; 16];
    let (mut kind, mut size) = (0, 0);
    // SAFETY: the set and node belong to this enumeration, and the property
    // buffer has exactly the advertised length.
    let ok = unsafe { SetupDiGetDevicePropertyW(set, node, &DEVPKEY_Device_ContainerId,
        &mut kind, id.as_mut_ptr(), 16, &mut size, 0) };
    // The system container can include several unrelated built-in devices.
    let root = [0,0,0,0,0,0,0,0,255,255,255,255,255,255,255,255];
    (ok != 0 && kind == DEVPROP_TYPE_GUID && size == 16 && id != [0; 16] && id != root && id != [255; 16]).then_some(id)
}

fn product(h: &HidInfo) -> String {
    let Ok(handle) = Handle::open(&h.path, 0, 0) else { return String::new() };
    let mut buf = [0u16; 256];
    // SAFETY: the zero-access handle stays open for the call. Size is in bytes.
    if !unsafe { HidD_GetProductString(handle.0, buf.as_mut_ptr().cast(), size_of::<[u16; 256]>() as u32) } {
        return String::new();
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let clean: String = String::from_utf16_lossy(&buf[..end]).chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).take(96).collect();
    clean.trim().to_owned()
}

impl HidInfo {
    pub fn controls_light(&self, id: LightId) -> bool {
        match id {
            LightId::Keyboard | LightId::Mousemat => crate::razer::supports(self, id),
            LightId::Board => crate::aura::supports(self),
            LightId::Ram => false,
        }
    }
}

fn classify(h: &HidInfo) -> (&'static str, i32, u8) {
    use crate::mouse;
    if h.controls_light(LightId::Keyboard) { return ("Keyboard", 1, 0) }
    if h.controls_light(LightId::Mousemat) { return ("Mousemat", 2, 0) }
    if h.controls_light(LightId::Board) { return ("Lighting controller", 3, 0) }
    if mouse::supports(h) { return ("Mouse", 4, 0) }
    // USB HID Usage Tables. A keyboard often advertises media and vendor
    // collections too. Prefer the useful control over those secondary names.
    match (h.page, h.usage) {
        (1, 2) => ("Mouse", 0, 3),
        (1, 4) => ("Joystick", 0, 1),
        (1, 5) => ("Gamepad", 0, 1),
        (1, 6) => ("Keyboard", 0, 2),
        (1, 7) => ("Keypad", 0, 2),
        (1, 8) => ("Multi-axis controller", 0, 1),
        (0x0d, 2) => ("Pen", 0, 1),
        (0x0d, 4) => ("Touchscreen", 0, 1),
        (0x0d, 5) => ("Touchpad", 0, 1),
        (0x59, 1) => ("Lighting", 0, 4),
        (0x0c, 1) => ("Media controls", 0, 5),
        (0x20, _) => ("Sensor", 0, 6),
        _ => ("HID device", 0, 7),
    }
}

fn group(entries: Vec<(HidInfo, Option<Container>, String)>) -> Vec<Peripheral> {
    let mut rows: Vec<(Option<Container>, u16, u16, u8, Peripheral)> = Vec::new();
    for (h, key, name) in entries {
        let (kind, control, rank) = classify(&h);
        if let Some((_, _, _, prior, item)) = rows.iter_mut().find(|(id, v, p, _, _)|
                key.is_some() && *id == key && *v == h.vid && *p == h.pid) {
            if item.name.is_empty() || rank < *prior && !name.is_empty() { item.name = name }
            if rank < *prior { item.kind = kind; item.control = control; *prior = rank; }
        } else {
            rows.push((key, h.vid, h.pid, rank, Peripheral { name, kind, control }));
        }
    }
    let mut out: Vec<_> = rows.into_iter().map(|(_, _, _, _, mut item)| {
        if item.name.is_empty() { item.name = item.kind.to_owned(); }
        item
    }).collect();
    out.sort_by_key(|p| (p.kind, p.name.to_lowercase()));
    out
}

pub fn connected() -> Vec<Peripheral> {
    let devices = if let Some(stand_ins) = fake::enumerate() {
        stand_ins.into_iter().map(|h| (h, None, String::new())).collect()
    } else {
        present(|h, set, node| {
            let name = product(&h);
            (h, container(set, node), name)
        })
    };
    group(devices)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ordinary(page: u16, usage: u16) -> HidInfo {
        HidInfo::fake("fixture", 0xbeef, 0xabcd, page, usage, 91)
    }
    #[test]
    fn other_makes_are_visible_without_a_vendor_driver() {
        let rows = group(vec![
            (ordinary(12,1), Some([1;16]), "Media".into()),
            (ordinary(1,6), Some([1;16]), "Travel keyboard".into()),
            (ordinary(1,6), Some([2;16]), "Travel keyboard".into()),
            (ordinary(1,2), None, String::new()),
            (ordinary(0x59,1), None, String::new()),
            (ordinary(0x0d,4), None, String::new()),
            (ordinary(0xff00,2), None, String::new()),
        ]);
        assert_eq!(rows.len(), 6);
        assert_eq!(rows.iter().filter(|r| r.name == "Travel keyboard").count(), 2);
        assert!(rows.iter().all(|r| r.control == 0 && !r.name.is_empty()));
        assert!(rows.iter().any(|r| r.kind == "Touchscreen"));
        assert!(group(Vec::new()).is_empty());
    }
    #[test]
    fn a_matching_name_or_pid_cannot_enable_device_commands() {
        let mut h = ordinary(1,2);
        h.pid = 0xC099;
        assert_eq!(classify(&h).1, 0);
        h.vid = 0x046D;
        assert_eq!(classify(&h).1, 0);
        h.page = 0xff00;
        assert_eq!(classify(&h).1, 4);
        h.output_len = 1;
        assert_eq!(classify(&h).1, 0);
        let wrong = HidInfo::fake("keyboard", 0x1532, 0x0293, 1, 6, 90);
        assert_eq!(classify(&wrong).1, 0);
    }
}
