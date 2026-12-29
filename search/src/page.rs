//! The picker controllers have two destinations. A shortcut writes directly to
//! its window. The main window asks a worker for one screenful, with no Slint
//! window, event loop, or clipboard listener on that worker.

#[macro_export]
macro_rules! picker_view {
    ($popup:ident, $($name:ident: $ty:ty, $set:ident $(, $get:ident)?;)*) => {
        #[derive(Default)]
        pub struct Page {
            $(pub $name: std::cell::RefCell<$ty>,)*
        }
        pub trait View {
            const EMBEDDED: bool = false;
            $(fn $set(&self, value: $ty);
              $(fn $get(&self) -> $ty;)? )*
            fn get_trouble_tall(&self) -> f32 { 0.0 }
            fn resize(&self, _size: slint::LogicalSize) {}
            fn invoke_start(&self) {}
        }
        impl View for $popup {
            $(fn $set(&self, value: $ty) { self.$set(value); }
              $(fn $get(&self) -> $ty { self.$get() })? )*
            fn get_trouble_tall(&self) -> f32 { self.get_trouble_tall() }
            fn resize(&self, size: slint::LogicalSize) { self.window().set_size(size); }
            fn invoke_start(&self) { self.invoke_start(); }
        }
        impl View for Page {
            const EMBEDDED: bool = true;
            $(fn $set(&self, value: $ty) { self.$name.replace(value); }
              $(fn $get(&self) -> $ty { self.$name.borrow().clone() })? )*
        }
    };
}
