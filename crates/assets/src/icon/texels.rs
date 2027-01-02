//! The texels of item sprites, which need no memory of their own in a mapped carrier.

use std::{fmt, ops::Deref, sync::Arc};

/// RGBA8 texels that their owners share instead of copying them.
#[derive(Clone)]
pub enum IconTexels {
    Loaded(Arc<[u8]>),
    /// Part of a file that stays mapped. The system may drop these pages and read them again.
    Mapped(&'static [u8]),
}

impl IconTexels {
    /// The same texels in memory, where only those of a file have to be copied first.
    #[must_use]
    pub fn loaded(&self) -> Arc<[u8]> {
        match self {
            Self::Loaded(texels) => Arc::clone(texels),
            Self::Mapped(texels) => Arc::from(*texels),
        }
    }

    /// The texels for changing, as a copy of their own if anything else has them too.
    pub fn make_mut(&mut self) -> &mut [u8] {
        if let Self::Mapped(texels) = *self {
            *self = texels.into();
        }
        let Self::Loaded(texels) = self else {
            unreachable!("mapped texels were copied")
        };
        Arc::make_mut(texels)
    }
}

impl<T> From<T> for IconTexels
where
    Arc<[u8]>: From<T>,
{
    fn from(texels: T) -> Self {
        Self::Loaded(texels.into())
    }
}

impl FromIterator<u8> for IconTexels {
    fn from_iter<I: IntoIterator<Item = u8>>(texels: I) -> Self {
        Self::Loaded(texels.into_iter().collect())
    }
}

impl Deref for IconTexels {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Self::Loaded(texels) => texels,
            Self::Mapped(texels) => texels,
        }
    }
}

impl AsRef<[u8]> for IconTexels {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl PartialEq for IconTexels {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for IconTexels {}

impl fmt::Debug for IconTexels {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(formatter)
    }
}
