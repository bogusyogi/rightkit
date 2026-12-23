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
    /// The link names no playlist or channel.
    pub not_a_playlist: &'static str,
    /// The user cancelled the listing of a playlist.
    pub playlist_cancelled: &'static str,
    pub playlist_empty: &'static str,
    /// The link names no profile page.
    pub not_a_profile: &'static str,
    /// Listing a profile needs a sign-in; `{platform}` is the platform.
    pub profile_sign_in: &'static str,
    pub profile_unavailable: &'static str,
    /// The profile shows no posts with images; TikTok calls them photo posts.
    pub profile_no_images: &'static str,
    pub profile_no_photos: &'static str,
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
        not_a_playlist: "not_a_playlist",
        playlist_cancelled: "playlist_cancelled",
        playlist_empty: "playlist_empty",
        not_a_profile: "not_a_profile",
        profile_sign_in: "profile_sign_in: {platform}",
        profile_unavailable: "profile_unavailable",
        profile_no_images: "profile_no_images",
        profile_no_photos: "profile_no_photos",
    };
}
