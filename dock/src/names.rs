//! Names for screen readers, and for an agent driving the screen: each cell says what it is, where it is, and can be
//! pressed. A toolkit would do this for us. Drawing by hand, it's done here with Windows' UI Automation.
//!
//! It costs nothing until somebody asks: Windows' automation library isn't loaded, and nothing here runs, until a
//! screen reader or an agent asks a dock window what's in it.

// Windows' own names for its numbers aren't in capitals, and they're matched on below.
#![allow(non_upper_case_globals)]

use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;

use windows::Win32::Foundation::*;
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayPutElement};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Accessibility::*;
use windows::core::{BSTR, Error, HRESULT, IUnknown, Interface, Result, implement, s, w};

use crate::model::Rect;

/// One thing a screen reader can land on.
#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    /// The same for the same cell from one drawing to the next, so a reader keeps its place.
    pub id: i32,
    /// A steady word for scripts: "start", "mic", or "app:" and the app's key.
    pub key: String,
    pub name: String,
    pub at: Rect,
}

/// What one dock window holds right now. The window's own code keeps this up to date, and the providers below read it.
#[derive(Default)]
pub struct Sheet {
    pub window: isize,
    pub title: String,
    pub at: Rect,
    pub cells: Vec<Named>,
    /// Told the cell's id when a reader presses it.
    pub press: Option<Rc<dyn Fn(i32)>>,
}

pub type Shared = Rc<RefCell<Sheet>>;

/// The three calls into Windows' automation library, found only when first needed.
struct Library {
    give: unsafe extern "system" fn(HWND, WPARAM, LPARAM, *mut c_void) -> LRESULT,
    host: unsafe extern "system" fn(HWND, *mut *mut c_void) -> HRESULT,
}

thread_local! {
    static LIBRARY: RefCell<Option<Option<Rc<Library>>>> = const { RefCell::new(None) };
}

fn library() -> Option<Rc<Library>> {
    LIBRARY.with(|l| {
        l.borrow_mut()
            .get_or_insert_with(|| {
                // Safety: the library is Windows' own, loaded from its system folder only, and both names are its
                // documented ones with the signatures Microsoft gives for them.
                unsafe {
                    let lib = LoadLibraryExW(w!("uiautomationcore.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
                    let give = GetProcAddress(lib, s!("UiaReturnRawElementProvider"))?;
                    let host = GetProcAddress(lib, s!("UiaHostProviderFromHwnd"))?;
                    Some(Rc::new(Library { give: std::mem::transmute(give), host: std::mem::transmute(host) }))
                }
            })
            .clone()
    })
}

/// Whether anything has ever asked. If not, the automation library was never loaded.
pub fn asked() -> bool {
    LIBRARY.with(|l| l.borrow().is_some())
}

/// Answer Windows' "what's in this window?" (WM_GETOBJECT). None means it wasn't that question.
pub fn answer(sheet: &Shared, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    if lparam.0 as i32 != UiaRootObjectId {
        return None;
    }
    let lib = library()?;
    let root: IRawElementProviderSimple = Root { sheet: sheet.clone() }.into();
    let window = HWND(sheet.borrow().window as *mut c_void);
    // Safety: the provider is a live COM object, and Windows takes its own reference to it.
    Some(unsafe { (lib.give)(window, wparam, lparam, root.as_raw()) })
}

/// Tell Windows a window is going, so readers let go of what they held. Does nothing if nobody ever asked.
pub fn gone(window: isize) {
    if !asked() {
        return;
    }
    if let Some(lib) = library() {
        // Safety: zeros and no provider is the documented way to say the window's providers are finished.
        unsafe { (lib.give)(HWND(window as *mut c_void), WPARAM(0), LPARAM(0), std::ptr::null_mut()) };
    }
}

fn nothing<T>() -> Result<T> {
    // "Fine, and there isn't one": how these calls say no.
    Err(Error::empty())
}

fn options() -> ProviderOptions {
    ProviderOptions_ServerSideProvider | ProviderOptions_UseComThreading
}

/// The window itself: a toolbar that holds the cells.
#[implement(IRawElementProviderSimple, IRawElementProviderFragment, IRawElementProviderFragmentRoot)]
struct Root {
    sheet: Shared,
}

/// One cell: a button.
#[implement(IRawElementProviderSimple, IRawElementProviderFragment, IInvokeProvider)]
struct Cell {
    sheet: Shared,
    id: i32,
}

impl Root {
    fn cell(&self, at: usize) -> Result<IRawElementProviderFragment> {
        match self.sheet.borrow().cells.get(at) {
            Some(c) => Ok(Cell { sheet: self.sheet.clone(), id: c.id }.into()),
            None => nothing(),
        }
    }
}

impl IRawElementProviderSimple_Impl for Root_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(options())
    }

    fn GetPatternProvider(&self, _pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        nothing()
    }

    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let sheet = self.sheet.borrow();
        Ok(match property {
            UIA_NamePropertyId => VARIANT::from(BSTR::from(sheet.title.as_str())),
            UIA_ControlTypePropertyId => VARIANT::from(UIA_ToolBarControlTypeId.0),
            UIA_FrameworkIdPropertyId => VARIANT::from(BSTR::from("Rocker")),
            UIA_IsControlElementPropertyId | UIA_IsContentElementPropertyId | UIA_IsEnabledPropertyId => VARIANT::from(true),
            UIA_IsKeyboardFocusablePropertyId => VARIANT::from(false),
            _ => VARIANT::default(),
        })
    }

    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        let lib = library().ok_or_else(Error::empty)?;
        let mut out = std::ptr::null_mut();
        // Safety: Windows fills `out` with a provider it has counted for us, or leaves it empty.
        unsafe {
            (lib.host)(HWND(self.sheet.borrow().window as *mut c_void), &mut out).ok()?;
            if out.is_null() { nothing() } else { Ok(IRawElementProviderSimple::from_raw(out)) }
        }
    }
}

impl IRawElementProviderFragment_Impl for Root_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let last = self.sheet.borrow().cells.len().checked_sub(1);
        match (direction, last) {
            (NavigateDirection_FirstChild, Some(_)) => self.cell(0),
            (NavigateDirection_LastChild, Some(last)) => self.cell(last),
            _ => nothing(),
        }
    }

    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        // The window's own number is its ID, and Windows supplies that.
        nothing()
    }

    fn BoundingRectangle(&self) -> Result<UiaRect> {
        Ok(shape(self.sheet.borrow().at))
    }

    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        nothing()
    }

    fn SetFocus(&self) -> Result<()> {
        // The dock never takes the keyboard.
        Ok(())
    }

    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(Root { sheet: self.sheet.clone() }.into())
    }
}

impl IRawElementProviderFragmentRoot_Impl for Root_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        let found = self.sheet.borrow().cells.iter().position(|c| c.at.holds(x as i32, y as i32));
        match found {
            Some(at) => self.cell(at),
            None => Ok(Root { sheet: self.sheet.clone() }.into()),
        }
    }

    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        nothing()
    }
}

impl Cell_Impl {
    fn place(&self) -> Option<usize> {
        self.sheet.borrow().cells.iter().position(|c| c.id == self.id)
    }

    fn other(&self, at: Option<usize>) -> Result<IRawElementProviderFragment> {
        let id = at.and_then(|i| self.sheet.borrow().cells.get(i).map(|c| c.id));
        match id {
            Some(id) => Ok(Cell { sheet: self.sheet.clone(), id }.into()),
            None => nothing(),
        }
    }
}

impl IRawElementProviderSimple_Impl for Cell_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(options())
    }

    fn GetPatternProvider(&self, pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        if pattern == UIA_InvokePatternId {
            let me: IInvokeProvider = Cell { sheet: self.sheet.clone(), id: self.id }.into();
            return me.cast();
        }
        nothing()
    }

    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let sheet = self.sheet.borrow();
        // A cell that's gone since the reader last looked.
        let Some(cell) = sheet.cells.iter().find(|c| c.id == self.id) else { return Err(Error::from_hresult(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32))) };
        Ok(match property {
            UIA_NamePropertyId => VARIANT::from(BSTR::from(cell.name.as_str())),
            UIA_AutomationIdPropertyId => VARIANT::from(BSTR::from(cell.key.as_str())),
            UIA_ControlTypePropertyId => VARIANT::from(UIA_ButtonControlTypeId.0),
            UIA_FrameworkIdPropertyId => VARIANT::from(BSTR::from("Rocker")),
            UIA_IsControlElementPropertyId | UIA_IsContentElementPropertyId | UIA_IsEnabledPropertyId => VARIANT::from(true),
            UIA_IsKeyboardFocusablePropertyId | UIA_IsOffscreenPropertyId => VARIANT::from(false),
            _ => VARIANT::default(),
        })
    }

    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        nothing()
    }
}

impl IRawElementProviderFragment_Impl for Cell_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let at = self.place();
        match direction {
            NavigateDirection_Parent => Ok(Root { sheet: self.sheet.clone() }.into()),
            NavigateDirection_NextSibling => self.other(at.map(|i| i + 1)),
            NavigateDirection_PreviousSibling => self.other(at.and_then(|i| i.checked_sub(1))),
            _ => nothing(),
        }
    }

    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        // Safety: a new list of two whole numbers, filled from numbers that live until the calls return.
        unsafe {
            let list = SafeArrayCreateVector(VT_I4, 0, 2);
            for (i, v) in [UiaAppendRuntimeId as i32, self.id].iter().enumerate() {
                SafeArrayPutElement(list, &(i as i32), v as *const i32 as *const c_void)?;
            }
            Ok(list)
        }
    }

    fn BoundingRectangle(&self) -> Result<UiaRect> {
        let sheet = self.sheet.borrow();
        Ok(sheet.cells.iter().find(|c| c.id == self.id).map(|c| shape(c.at)).unwrap_or_default())
    }

    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        nothing()
    }

    fn SetFocus(&self) -> Result<()> {
        Ok(())
    }

    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(Root { sheet: self.sheet.clone() }.into())
    }
}

impl IInvokeProvider_Impl for Cell_Impl {
    fn Invoke(&self) -> Result<()> {
        // Let go of the sheet before the press runs, because the press may redraw and change it.
        let press = self.sheet.borrow().press.clone();
        if let Some(press) = press {
            press(self.id);
        }
        Ok(())
    }
}

fn shape(r: Rect) -> UiaRect {
    UiaRect { left: r.x as f64, top: r.y as f64, width: r.w as f64, height: r.h as f64 }
}
