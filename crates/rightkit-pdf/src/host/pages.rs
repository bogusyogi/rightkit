//! Page organiser edits, prepared for the verified save path (feature `merge`).
//!
//! The organiser sends one [`PageLayout`] per save: the pages the result keeps, in their new order,
//! each with the quarter turns to add, plus an optional block of pages from another document to
//! insert. [`prepare_layout`] applies those steps to the source bytes with the engine in
//! [`crate::organize`] and [`crate::merge`], and returns one candidate. The host then stages that
//! candidate with [`crate::save::stage_prepared_save`] against the source digest it read, and
//! commits it with [`crate::commit::commit_pdf_save`]. The stale-file check and the atomic
//! replacement are therefore the ones every other save uses.
//!
//! [`split_pages`] builds a new document from selected pages. The host stages it the same way and
//! commits it to the new path.
//!
//! Nothing in this module touches the disk or holds a save token.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::inspect::load_pdf;
use crate::merge::{select_pages, MergeError};
use crate::organize::{
    crop_pages, delete_pages, insert_pages, reorder_pages, rotate_pages, uncrop_pages, CropInsets,
    OrganizeError,
};

/// Longest page list accepted in one request. Lists come from the webview, so they are bounded.
pub const MAX_PAGE_LIST: usize = 10_000;

/// What a crop cuts from each side of a page, as fractions (0 to 1) of what the page shows now. The
/// sides are those of the page before any turn.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PageCrop {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

/// One page the result keeps. `page` is the 1-based number in the source document.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PageSlot {
    pub page: u32,
    /// Clockwise degrees added to the page: 0, 90, 180, 270, or the same turned the other way.
    #[serde(default)]
    pub degrees: i32,
    #[serde(default)]
    pub crop: Option<PageCrop>,
    /// Shows the page in full again. It happens before `crop`.
    #[serde(default)]
    pub uncrop: bool,
}

/// Pages of another document inserted before layout slot `at` (0 is the start, the slot count is
/// the end). `pages` lists 1-based pages of that document in the order wanted; `None` takes all.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MergeBlock {
    pub at: u32,
    #[serde(default)]
    pub pages: Option<Vec<u32>>,
}

/// The whole organiser result: the kept pages in order, and an optional merge block.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PageLayout {
    pub slots: Vec<PageSlot>,
    #[serde(default)]
    pub merge: Option<MergeBlock>,
}

/// A prepared result ready to stage. `bytes` is the complete candidate document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageCandidate {
    pub bytes: Vec<u8>,
    /// 1-based pages of `bytes` that the isolated render check must draw.
    pub affected_pages: Vec<u32>,
    pub page_count: u32,
}

#[derive(Debug, thiserror::Error)]
pub enum PageEditError {
    #[error("the page list has {0} entries; at most 10000 are allowed")]
    TooLong(usize),
    #[error("page {0} is listed more than once")]
    DuplicatePage(u32),
    #[error("page {0} is out of range")]
    PageOutOfRange(u32),
    #[error("the result would have no pages; keep at least one page")]
    DeletesEveryPage,
    #[error("rotation of {0} degrees is not a quarter turn")]
    InvalidRotation(i32),
    #[error("choose a document to merge in")]
    MissingMergeSource,
    #[error("{0}")]
    Organize(#[from] OrganizeError),
    #[error("{0}")]
    Merge(#[from] MergeError),
}

impl PageEditError {
    /// Stable snake_case code for the webview.
    pub fn code(&self) -> &'static str {
        match self {
            PageEditError::TooLong(_) => "too_long",
            PageEditError::DuplicatePage(_) => "duplicate_page",
            PageEditError::PageOutOfRange(_) => "page_out_of_range",
            PageEditError::DeletesEveryPage => "deletes_every_page",
            PageEditError::InvalidRotation(_) => "invalid_rotation",
            PageEditError::MissingMergeSource => "missing_merge_source",
            PageEditError::Organize(error) => error.code(),
            PageEditError::Merge(error) => merge_code(error),
        }
    }
}

fn merge_code(error: &MergeError) -> &'static str {
    match error {
        MergeError::Empty => "empty",
        MergeError::Parse { .. } => "parse",
        MergeError::Encrypted(_) => "encrypted",
        MergeError::PageOutOfRange(_) => "page_out_of_range",
        MergeError::Write(_) => "write",
    }
}

/// What the webview receives when an edit is refused: a stable code and a plain message.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct PageEditFailure {
    pub code: &'static str,
    pub message: String,
}

impl From<&PageEditError> for PageEditFailure {
    fn from(error: &PageEditError) -> Self {
        PageEditFailure {
            code: error.code(),
            message: error.to_string(),
        }
    }
}

fn check_len(len: usize) -> Result<(), PageEditError> {
    if len > MAX_PAGE_LIST {
        Err(PageEditError::TooLong(len))
    } else {
        Ok(())
    }
}

fn check_degrees(degrees: i32) -> Result<(), PageEditError> {
    match degrees {
        0 | 90 | 180 | 270 | -90 | -180 | -270 => Ok(()),
        other => Err(PageEditError::InvalidRotation(other)),
    }
}

/// Wraps finished bytes, reloading them so the page count is known before anything is staged.
fn candidate(bytes: Vec<u8>, affected: Option<Vec<u32>>) -> Result<PageCandidate, PageEditError> {
    let doc = load_pdf(&bytes)
        .map_err(|_| OrganizeError::Verification("the result does not reload".to_owned()))?;
    let page_count = u32::try_from(doc.get_pages().len())
        .map_err(|_| OrganizeError::Verification("the result has too many pages".to_owned()))?;
    if page_count == 0 {
        return Err(OrganizeError::Empty.into());
    }
    let affected_pages = affected.unwrap_or_else(|| (1..=page_count).collect());
    Ok(PageCandidate {
        bytes,
        affected_pages,
        page_count,
    })
}

/// Applies `layout` to `source` and returns the candidate document.
///
/// Order of work: quarter turns and crops on the source numbering, then deletion of pages the layout does
/// not keep, then reordering of the kept pages, then the merge block. Deleting every page is
/// refused before any engine call. `other` is the bytes of the document named by the merge block,
/// read by the host; it is required only when the layout has a merge block.
pub fn prepare_layout(
    source: &[u8],
    layout: &PageLayout,
    other: Option<&[u8]>,
) -> Result<PageCandidate, PageEditError> {
    check_len(layout.slots.len())?;
    for slot in &layout.slots {
        check_degrees(slot.degrees)?;
    }
    if let Some(pages) = layout.merge.as_ref().and_then(|merge| merge.pages.as_ref()) {
        check_len(pages.len())?;
    }
    if layout.slots.is_empty() {
        return Err(PageEditError::DeletesEveryPage);
    }

    let source_doc = load_pdf(source)
        .map_err(|_| OrganizeError::Parse("the document could not be parsed".to_owned()))?;
    let count = u32::try_from(source_doc.get_pages().len()).unwrap_or(u32::MAX);

    let mut kept: BTreeSet<u32> = BTreeSet::new();
    for slot in &layout.slots {
        if slot.page == 0 || slot.page > count {
            return Err(PageEditError::PageOutOfRange(slot.page));
        }
        if !kept.insert(slot.page) {
            return Err(PageEditError::DuplicatePage(slot.page));
        }
    }

    // Quarter turns first, while the source numbering still holds. One engine call per distinct turn.
    let mut turns: BTreeMap<i32, Vec<u32>> = BTreeMap::new();
    for slot in &layout.slots {
        if slot.degrees != 0 {
            turns.entry(slot.degrees).or_default().push(slot.page);
        }
    }
    let mut current = source.to_vec();
    for (degrees, pages) in &turns {
        current = rotate_pages(&current, pages, *degrees)?;
    }
    let full: Vec<u32> = layout
        .slots
        .iter()
        .filter(|slot| slot.uncrop)
        .map(|slot| slot.page)
        .collect();
    if !full.is_empty() {
        current = uncrop_pages(&current, &full)?;
    }
    let crops: Vec<(u32, CropInsets)> = layout
        .slots
        .iter()
        .filter_map(|slot| {
            let PageCrop {
                left,
                top,
                right,
                bottom,
            } = slot.crop?;
            Some((
                slot.page,
                CropInsets {
                    left,
                    top,
                    right,
                    bottom,
                },
            ))
        })
        .collect();
    if !crops.is_empty() {
        current = crop_pages(&current, &crops)?;
    }

    let deleted: Vec<u32> = (1..=count).filter(|page| !kept.contains(page)).collect();
    if !deleted.is_empty() {
        current = delete_pages(&current, &deleted)?;
    }

    // After deletion the kept pages are numbered 1..=kept in their source order. The layout gives
    // the new order as positions in that numbering.
    let sorted_kept: Vec<u32> = kept.iter().copied().collect();
    let order: Vec<u32> = layout
        .slots
        .iter()
        .map(|slot| {
            let index = sorted_kept.partition_point(|page| *page < slot.page);
            u32::try_from(index + 1).unwrap_or(u32::MAX)
        })
        .collect();
    let in_order = order
        .iter()
        .enumerate()
        .all(|(index, page)| usize::try_from(*page).is_ok_and(|page| page == index + 1));
    if !in_order {
        current = reorder_pages(&current, &order)?;
    }

    if let Some(merge) = &layout.merge {
        let other = other.ok_or(PageEditError::MissingMergeSource)?;
        current = insert_pages(&current, merge.at, other, merge.pages.as_deref())?;
    }

    // Pages that were neither changed nor moved need no drawing to check.
    let in_place = deleted.is_empty() && in_order && layout.merge.is_none();
    let affected = in_place.then(|| {
        layout
            .slots
            .iter()
            .filter(|slot| slot.degrees != 0 || slot.crop.is_some() || slot.uncrop)
            .map(|slot| slot.page)
            .collect::<Vec<u32>>()
    });
    candidate(current, affected.filter(|pages| !pages.is_empty()))
}

/// Builds a new document from `pages` (1-based, in the order given, repeats allowed) of `source`.
/// The host commits it to a new path; the source file is not changed.
pub fn split_pages(source: &[u8], pages: &[u32]) -> Result<PageCandidate, PageEditError> {
    check_len(pages.len())?;
    if pages.is_empty() {
        return Err(OrganizeError::NoPagesSelected.into());
    }
    let bytes = select_pages(source, pages)?;
    candidate(bytes, None)
}
