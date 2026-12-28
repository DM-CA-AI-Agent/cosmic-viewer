//! The few libcosmic names that `viewer-core` and `viewer-config` use.

pub use cosmic_config;

pub mod widget {
    pub mod image {
        use std::sync::Arc;

        /// Decoded pixels, straight-alpha RGBA.
        #[derive(Clone, Debug)]
        pub struct Handle {
            pub width: u32,
            pub height: u32,
            pub pixels: Arc<Vec<u8>>,
        }

        impl Handle {
            pub fn from_rgba(width: u32, height: u32, pixels: impl Into<Vec<u8>>) -> Self {
                Self {
                    width,
                    height,
                    pixels: Arc::new(pixels.into()),
                }
            }
        }
    }
}

pub mod iced {
    pub mod clipboard {
        pub mod mime {
            use std::borrow::Cow;

            pub trait AsMimeTypes {
                fn available(&self) -> Cow<'static, [String]>;
                fn as_bytes(&self, mime_type: &str) -> Option<Cow<'static, [u8]>>;
            }
        }
    }
}

/// The GPUI app takes its theme from `cosmic-gpui`; these only let
/// `AppTheme::theme` compile.
pub mod theme {
    pub struct ThemeType;

    impl ThemeType {
        pub fn prefer_dark(&mut self, _: Option<bool>) {}
    }

    pub struct Theme {
        pub theme_type: ThemeType,
    }

    fn theme() -> Theme {
        Theme {
            theme_type: ThemeType,
        }
    }

    pub fn system_dark() -> Theme {
        theme()
    }

    pub fn system_light() -> Theme {
        theme()
    }

    pub fn system_preference() -> Theme {
        theme()
    }
}
