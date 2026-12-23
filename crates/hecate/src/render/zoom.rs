//! Screen zoom and colour filters: the last step before a screen is shown.
//!
//! A slot: nothing is built yet, and every screen is shown as drawn.

use smithay::backend::renderer::element::{Element, Id, RenderElement};
use smithay::backend::renderer::gles::{GlesError, GlesFrame, GlesRenderer};
use smithay::backend::renderer::utils::CommitCounter;
use smithay::output::Output;
use smithay::utils::user_data::UserDataMap;
use smithay::utils::{Buffer, Physical, Rectangle, Scale};

use super::HecateElement;
use crate::state::Hecate;

/// How far in, and which filter.
#[derive(Debug, Default)]
pub struct Zoom {}

/// The zoomed or filtered picture of a screen. There is none yet.
#[derive(Debug)]
pub enum ZoomElement {}

impl Hecate {
    /// What `output` shows, given everything on it (topmost first, the cursor included). Runs
    /// for every frame of every screen, locked ones and the login screen too, so it hands
    /// `elements` straight back while there is nothing to do.
    ///
    /// Screenshots, shared monitors and the colour picker see the screen without it; a virtual
    /// output's stream shows it. A mirror copies its source without it: `output` can be the
    /// mirror itself, whose only element is that copy.
    pub(super) fn zoom_elements(
        &self,
        _renderer: &mut GlesRenderer,
        _output: &Output,
        elements: Vec<HecateElement>,
    ) -> Vec<HecateElement> {
        elements
    }
}

impl Element for ZoomElement {
    fn id(&self) -> &Id {
        match *self {}
    }

    fn current_commit(&self) -> CommitCounter {
        match *self {}
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        match *self {}
    }

    fn geometry(&self, _scale: Scale<f64>) -> Rectangle<i32, Physical> {
        match *self {}
    }
}

impl RenderElement<GlesRenderer> for ZoomElement {
    fn draw(
        &self,
        _frame: &mut GlesFrame<'_, '_>,
        _src: Rectangle<f64, Buffer>,
        _dst: Rectangle<i32, Physical>,
        _damage: &[Rectangle<i32, Physical>],
        _opaque_regions: &[Rectangle<i32, Physical>],
        _cache: Option<&UserDataMap>,
    ) -> Result<(), GlesError> {
        match *self {}
    }
}
