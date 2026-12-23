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
    /// The download's stage lines.
    pub stage_starting: &'static str,
    pub stage_download_started: &'static str,
    /// `{progress}` is the percentage, then the size and speed.
    pub stage_progress: &'static str,
    pub stage_retrying: &'static str,
    pub stage_locating: &'static str,
    pub stage_converting_file: &'static str,
    pub stage_converting: &'static str,
    pub stage_converted: &'static str,
    /// The carousel's stage lines.
    pub stage_carousel_opened: &'static str,
    pub stage_carousel_checking: &'static str,
    pub stage_carousel_capturing: &'static str,
    pub stage_carousel_advanced: &'static str,
    pub stage_carousel_caption: &'static str,
    pub stage_carousel_originals: &'static str,
    /// `{path}` is the local file.
    pub file_missing: &'static str,
    pub no_media_downloaded: &'static str,
    /// `{seconds}` is the limit.
    pub carousel_timed_out: &'static str,
    pub playlist_timed_out: &'static str,
    /// `{error}` is the end of the downloader's output.
    pub playlist_not_listed: &'static str,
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
        stage_starting: "stage_starting",
        stage_download_started: "stage_download_started",
        stage_progress: "stage_progress: {progress}",
        stage_retrying: "stage_retrying",
        stage_locating: "stage_locating",
        stage_converting_file: "stage_converting_file",
        stage_converting: "stage_converting",
        stage_converted: "stage_converted",
        stage_carousel_opened: "stage_carousel_opened",
        stage_carousel_checking: "stage_carousel_checking",
        stage_carousel_capturing: "stage_carousel_capturing",
        stage_carousel_advanced: "stage_carousel_advanced",
        stage_carousel_caption: "stage_carousel_caption",
        stage_carousel_originals: "stage_carousel_originals",
        file_missing: "file_missing: {path}",
        no_media_downloaded: "no_media_downloaded",
        carousel_timed_out: "carousel_timed_out: {seconds}",
        playlist_timed_out: "playlist_timed_out",
        playlist_not_listed: "playlist_not_listed: {error}",
    };
}
