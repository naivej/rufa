//! Independent Refine systems for one immutable set of game data.

use refine_core::{SolOwned, Src};
use std::sync::OnceLock;

pub(crate) struct FittingSource {
    #[cfg(test)]
    pub(crate) systems: std::sync::atomic::AtomicUsize,
    data: Src,
    fitting: OnceLock<Box<SolOwned>>,
    compatible: OnceLock<Box<SolOwned>>,
}

impl FittingSource {
    pub(super) fn new(data: Src) -> Self {
        Self {
            #[cfg(test)]
            systems: std::sync::atomic::AtomicUsize::new(0),
            data,
            fitting: OnceLock::new(),
            compatible: OnceLock::new(),
        }
    }

    pub(crate) fn fitting(&self) -> SolOwned {
        self.fresh(&self.fitting, SolOwned::new_with_pyfa_fitting)
    }

    pub(crate) fn compatible(&self) -> SolOwned {
        self.fresh(&self.compatible, SolOwned::new_with_pyfa_compatibility)
    }

    fn fresh(&self, blank: &OnceLock<Box<SolOwned>>, create: fn(&Src) -> SolOwned) -> SolOwned {
        #[cfg(test)]
        self.systems
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // Refine reserves space for a large system at construction. Its public
        // Clone copies populated state and shares immutable game data. Retain
        // an empty clone per mode so even the template sheds that reservation.
        // Every setter, item, simulation and stat query runs on a private copy.
        let template = blank.get_or_init(|| Box::new(create(&self.data).clone()));
        template.as_ref().clone()
    }

    #[cfg(test)]
    pub(crate) fn raw(&self) -> &Src {
        &self.data
    }
}
