//! The page gets only the visible rows and their preview. Keep images in
//! their original pixels. Never serialize a store, search action, or index.
//! Both ends are the same executable. Each list below specifies both ends.

use desk_clipboard::window as clip;
use desk_search::window as search;
use slint::{Color, ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};

use crate::tools::steady;
use crate::{ClipRow, DeskWindow, Finder, History, Kid, RecentFile, SearchRow, Use};

trait Write {
    fn put(&self, out: &mut Vec<u8>);
}
trait Read: Sized {
    fn get(data: &mut &[u8]) -> Option<Self>;
    /// What to set, or None when what's there was changed in place.
    fn settle(self, _now: impl FnOnce() -> Self) -> Option<Self> { Some(self) }
}

macro_rules! number {
    ($t:ty) => {
        impl Write for $t {
            fn put(&self, out: &mut Vec<u8>) {
                out.extend(self.to_le_bytes());
            }
        }
        impl Read for $t {
            fn get(data: &mut &[u8]) -> Option<Self> {
                Some(Self::from_le_bytes(data.split_off(..4)?.try_into().ok()?))
            }
        }
    };
}
number!(i32);
number!(u32);
number!(f32);

impl Write for bool {
    fn put(&self, out: &mut Vec<u8>) {
        out.push(*self as u8);
    }
}
impl Read for bool {
    fn get(data: &mut &[u8]) -> Option<Self> {
        Some(*data.split_off_first()? != 0)
    }
}
impl Write for SharedString {
    fn put(&self, out: &mut Vec<u8>) {
        (self.len() as u32).put(out);
        out.extend_from_slice(self.as_bytes());
    }
}
impl Read for SharedString {
    fn get(data: &mut &[u8]) -> Option<Self> {
        let n = u32::get(data)? as usize;
        Some(std::str::from_utf8(data.split_off(..n)?).ok()?.into())
    }
}
impl Write for Color {
    fn put(&self, out: &mut Vec<u8>) {
        self.as_argb_encoded().put(out);
    }
}
impl Read for Color {
    fn get(data: &mut &[u8]) -> Option<Self> {
        Some(Self::from_argb_encoded(u32::get(data)?))
    }
}
impl Write for Image {
    fn put(&self, out: &mut Vec<u8>) {
        let Some(p) = self.to_rgba8().filter(|p| p.width() > 0 && p.height() > 0) else {
            return 0u32.put(out);
        };
        p.width().put(out);
        p.height().put(out);
        out.extend_from_slice(p.as_bytes());
    }
}
impl Read for Image {
    fn get(data: &mut &[u8]) -> Option<Self> {
        let w = u32::get(data)?;
        if w == 0 {
            return Some(Self::default());
        }
        let h = u32::get(data)?;
        if w > 4096 || h == 0 || h > 4096 {
            return None;
        }
        let pixels = data.split_off(..(w * h * 4) as usize)?;
        Some(Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(pixels, w, h)))
    }
}
impl<T: Write + Clone + 'static> Write for ModelRc<T> {
    fn put(&self, out: &mut Vec<u8>) {
        (self.row_count() as u32).put(out);
        for row in self.iter() {
            row.put(out);
        }
    }
}
impl<T: Read + Clone + PartialEq + 'static> Read for ModelRc<T> {
    fn get(data: &mut &[u8]) -> Option<Self> {
        let count = u32::get(data)?;
        if count > 1024 {
            return None;
        }
        let rows = (0..count).map(|_| T::get(data)).collect::<Option<Vec<_>>>()?;
        Some(ModelRc::new(VecModel::from(rows)))
    }
    // The rows stay the same ones, so a click or a double-click isn't lost to the answer that came in between.
    fn settle(self, now: impl FnOnce() -> Self) -> Option<Self> {
        steady::keep(&now(), self.iter().collect())
    }
}

macro_rules! row {
    ($source:ty, $target:ident, $($field:ident),*) => {
        impl Write for $source {
            fn put(&self, out: &mut Vec<u8>) { $(self.$field.put(out);)* }
        }
        impl Read for $target {
            fn get(data: &mut &[u8]) -> Option<Self> {
                Some(Self { $($field: Read::get(data)?,)* })
            }
        }
    };
}

row!(search::Row, SearchRow, before, hit, after, name, near, verb, shape, colour, picture, has_picture, seen, when, id);
row!(search::Kid, Kid, name, dir);
row!(search::Use, Use, name, amount, share);
row!(search::RecentFile, RecentFile, name, when);
row!(clip::Row, ClipRow, name, from, when, kind, colour, pinned, id, words, picture, has_picture);

macro_rules! page {
    ($source:ty, $global:ident, $encode:ident, $paint:ident, $clear:ident, $($field:ident => $setter:ident $getter:ident),* $(,)?) => {
        pub fn $encode(page: &$source) -> Vec<u8> {
            let mut out = Vec::new();
            page.typed.borrow().put(&mut out);
            $(page.$field.borrow().put(&mut out);)*
            out
        }
        pub fn $paint(ui: &DeskWindow, mut data: &[u8]) -> Option<()> {
            // Read the complete frame before changing anything on screen.
            let query = SharedString::get(&mut data)?;
            $(let $field = Read::get(&mut data)?;)*
            if !data.is_empty() { return None; }
            let view = ui.global::<$global>();
            if view.get_typed() != query { view.set_typed(query); }
            $(if let Some(new) = Read::settle($field, || view.$getter()) { view.$setter(new); })*
            Some(())
        }
        pub fn $clear(ui: &DeskWindow) {
            let view = ui.global::<$global>();
            $(view.$setter(Default::default());)*
        }
    };
}

page!(search::Page, Finder, search, paint_search, clear_search,
    reading => set_reading get_reading,
    looking => set_looking get_looking,
    detail_wait => set_detail_wait get_detail_wait,
    selection => set_selection get_selection,
    rows => set_rows get_rows,
    pinned => set_pinned get_pinned,
    home => set_home get_home,
    all_apps => set_all_apps get_all_apps,
    asking_clear => set_asking_clear get_asking_clear,
    power_open => set_power_open get_power_open,
    confirm_power => set_confirm_power get_confirm_power,
    power_choice => set_power_choice get_power_choice,
    key_target => set_key_target get_key_target,
    app_detail => set_app_detail get_app_detail,
    app_pin => set_app_pin get_app_pin,
    can_admin => set_can_admin get_can_admin,
    can_locate => set_can_locate get_can_locate,
    app_icon => set_app_icon get_app_icon,
    app_state => set_app_state get_app_state,
    app_files => set_app_files get_app_files,
    memory => set_memory get_memory,
    memory_total => set_memory_total get_memory_total,
    from => set_from get_from,
    chosen => set_chosen get_chosen,
    count => set_count get_count,
    left => set_left get_left,
    note => set_note get_note,
    trouble => set_trouble get_trouble,
    working => set_working get_working,
    two => set_two get_two,
    name => set_name get_name,
    verb => set_verb get_verb,
    place => set_place get_place,
    changed => set_changed get_changed,
    in_use => set_in_use get_in_use,
    is_file => set_is_file get_is_file,
    text => set_text get_text,
    picture => set_picture get_picture,
    kids => set_kids get_kids,
    more_kids => set_more_kids get_more_kids,
    uses => set_uses get_uses,
);

page!(clip::Page, History, clips, paint_clips, clear_clips,
    rows => set_rows get_rows,
    from => set_from get_from,
    chosen => set_chosen get_chosen,
    count => set_count get_count,
    found => set_found get_found,
    note => set_note get_note,
    trouble => set_trouble get_trouble,
    foot => set_foot get_foot,
    copied => set_copied get_copied,
    offer => set_offer get_offer,
    offers => set_offers get_offers,
    on => set_on get_on,
    retry_off => set_retry_off get_retry_off,
    manage => set_manage get_manage,
    any => set_any get_any,
    text => set_text get_text,
    is_colour => set_is_colour get_is_colour,
    colour => set_colour get_colour,
    picture => set_picture get_picture,
    picture_wide => set_picture_wide get_picture_wide,
    about => set_about get_about,
    pinned => set_pinned get_pinned,
    keep => set_keep get_keep,
    all => set_all get_all,
    loose => set_loose get_loose,
    edition => set_edition get_edition,
    offer_number => set_offer_number get_offer_number,
);

/// Each Search row's name, word, and ID, the pinned ones first, as the page gets them.
#[cfg(test)]
pub fn search_ids(mut data: &[u8]) -> Vec<(String, String, i32)> {
    let data = &mut data;
    SharedString::get(data).unwrap(); // typed
    bool::get(data).unwrap(); // reading
    SharedString::get(data).unwrap(); // looking
    SharedString::get(data).unwrap(); // detail_wait
    i32::get(data).unwrap(); // selection
    let (rows, pinned) = (ModelRc::<SearchRow>::get(data).unwrap(), ModelRc::<SearchRow>::get(data).unwrap());
    pinned.iter().chain(rows.iter()).map(|r| (r.name.into(), r.verb.into(), r.id)).collect()
}

/// The same for Clipboard history: the name, whether it's pinned, and the ID.
#[cfg(test)]
pub fn clip_ids(mut data: &[u8]) -> Vec<(String, bool, i32)> {
    let data = &mut data;
    SharedString::get(data).unwrap();
    ModelRc::<ClipRow>::get(data).unwrap().iter().map(|r| (r.name.into(), r.pinned, r.id)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_or_oversized_frame_cannot_be_displayed() {
        assert!(Image::get(&mut [u8::MAX; 8].as_slice()).is_none());
        assert!(SharedString::get(&mut [40, 0, 0, 0, 65].as_slice()).is_none());
        assert!(ModelRc::<ClipRow>::get(&mut [u8::MAX; 4].as_slice()).is_none());
        let source = clip::Row { name: "Dummy text".into(), pinned: true, ..Default::default() };
        let mut bytes = Vec::new();
        source.put(&mut bytes);
        for i in 0..bytes.len() {
            assert!(ClipRow::get(&mut &bytes[..i]).is_none());
        }
        let row = ClipRow::get(&mut bytes.as_slice()).unwrap();
        assert_eq!(row.name, "Dummy text");
        assert!(row.pinned);
    }
}
