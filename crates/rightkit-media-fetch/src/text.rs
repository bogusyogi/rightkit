//! The sentences the user reads. The host supplies them; this crate fills the marks.

/// The host's sentences. A `{name}` in a field's description is a mark the host puts where the
/// value goes.
#[derive(Debug, Clone, Copy)]
pub struct FetchText {
    /// No flow extracts this kind of job; `{kind}` is the job's kind.
    pub kind_unsupported: &'static str,
    /// The source has no images to save; `{kind}` is the job's kind.
    pub images_unsupported: &'static str,
    /// A sign-in wall; `{platform}` is the platform.
    pub sign_in_required: &'static str,
    /// A social platform's sign-in wall, where the plan has sign-in; `{platform}` is the platform.
    pub social_sign_in: &'static str,
    /// A social platform's sign-in wall, where the plan has none; `{platform}` is the platform.
    pub social_sign_in_needs_pro: &'static str,
    /// Instagram answered with an error page; `{page}` is the page's text.
    pub instagram_unavailable: &'static str,
    /// Transcript and download in one job.
    pub combined_media_needs_pro: &'static str,
    /// 4K or source quality.
    pub video_quality_needs_pro: &'static str,
    /// The images of a whole profile.
    pub profile_images_need_pro: &'static str,
}

impl FetchText {
    /// Every sentence is its own field name: for tests and checks, which have no app.
    pub const FIELD_NAMES: Self = Self {
        kind_unsupported: "kind_unsupported: {kind}",
        images_unsupported: "images_unsupported: {kind}",
        sign_in_required: "sign_in_required: {platform}",
        social_sign_in: "social_sign_in: {platform}",
        social_sign_in_needs_pro: "social_sign_in_needs_pro: {platform}",
        instagram_unavailable: "instagram_unavailable: {page}",
        combined_media_needs_pro: "combined_media_needs_pro",
        video_quality_needs_pro: "video_quality_needs_pro",
        profile_images_need_pro: "profile_images_need_pro",
    };
}
