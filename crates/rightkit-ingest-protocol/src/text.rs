//! The groups of [`crate::host::IngestText`]: the app's sentences by the part of the app that
//! shows them. The list after a field names the marks the app puts where the values go.

macro_rules! sentences {
    ($($(#[$about:meta])* $name:ident { $($(#[$field_about:meta])* $field:ident $([$($mark:literal),+])?,)+ })+) => {$(
        $(#[$about])*
        #[derive(Debug, Clone, Copy)]
        pub struct $name {
            $($(#[$field_about])* pub $field: &'static str,)+
        }

        impl $name {
            /// Every sentence is its own field name, then its marks: for tests and checks, which
            /// have no app.
            pub const FIELD_NAMES: Self = Self {
                $($field: concat!(stringify!($field) $(, ":" $(, " {", $mark, "}")+)?),)+
            };
        }
    )+};
}

sentences! {
    /// The engine process, as the window reports it.
    EngineText {
        /// A command got no answer in time.
        timeout ["seconds"],
        /// The engine restarted under a command.
        restarting,
        down,
        not_ready,
        request_too_large,
        /// The state lines.
        ready,
        recovered,
        restarted ["attempt"],
        stopped,
        stopped_for_good,
        gave_up,
        /// Another copy of the app holds the single-instance claim.
        already_running,
        /// A save failed and the engine did not take the earlier settings back.
        settings_not_restored ["error", "rollback"],
        /// The Doctor page without a report.
        doctor_failed ["error"],
        doctor_unavailable ["error"],
        /// A refusal without a message.
        request_failed,
        request_crashed,
        model_request_crashed,
        model_download_running,
        model_not_offered ["models"],
        profile_listing_busy,
        playlist_listing_busy,
        /// The Doctor line about speech.
        speech_service_running,
        speech_service_missing,
    }

    /// The iCloud sync state.
    SyncText {
        unavailable,
        /// A build without CloudKit.
        mac_only,
        /// A Mac build without the signed sync helper.
        helper_missing,
        answer_not_relayed ["error"],
        off,
        no_answer,
        /// A phone's request that this computer did not finish.
        phone_job_interrupted,
        phone_job_vanished,
        phone_job_failed,
        phone_transcript_unreadable ["error"],
    }

    /// A saved item and its files.
    FileText {
        no_transcript,
        no_media,
        transcript_missing ["path"],
        transcript_not_a_file ["path"],
        nothing_to_transcribe,
        media_gone,
        already_transcribing,
        /// Save As into the app's own data folder.
        save_in_app_data ["folder"],
        /// The output folder setting inside the app's own data folder.
        output_in_app_data ["folder"],
        export_only_in_folder,
        no_source,
        source_refused ["url"],
        /// Playback. A code goes before each of these.
        playback_request_invalid,
        playback_no_media,
        playback_media_gone,
        playback_ffmpeg_missing,
        playback_ffmpeg_unverified ["error"],
    }

    /// PDF and image jobs. The page lines are part of the saved text.
    DocumentText {
        pdf_needs_output_folder,
        image_needs_output_folder,
        file_missing ["path"],
        stage_pdf,
        stage_ocr_page ["page", "pages"],
        stage_image,
        stage_saving,
        /// The heading above one page's text.
        page_heading ["page"],
        scanned_pages_need_pro,
        pdfium_missing ["error"],
        no_pdf_text ["pages", "failures"],
        /// The notes below a partial text.
        pages_skipped ["pages"],
        pages_failed ["failures", "pages"],
        no_image_text,
        /// The Windows OCR fallback.
        ocr_model_unverified ["files"],
        ocr_model_missing ["path"],
        ocr_runtime_missing ["error"],
        ocr_model_in_use,
        /// The reason that `pdfium_missing` shows.
        pdfium_not_found ["library", "tried"],
    }

    /// The engine's command line.
    CliText {
        /// The whole help page.
        usage,
        already_queued ["input"],
        not_queued ["input", "error"],
        timed_out ["input"],
        job_ended ["stage"],
        /// A finished job without the files or the record it should have.
        timing_missing,
        record_missing,
        media_missing,
        nothing_to_copy ["folder"],
        out_needs_folder,
        workspace_given_twice,
        workspace_needs_folder,
        workspace_not_absolute,
        workspace_not_a_folder,
        video_quality_choices,
        audio_quality_choices,
        limit_not_positive,
        batch_needs_file,
        timeout_not_positive,
        timeout_too_large,
        unknown_option ["option"],
        no_inputs,
        extract_needs_media_link,
        one_quality_only,
        images_need_extract,
        images_take_no_quality,
        limit_needs_a_list,
        quality_needs_extract,
        extract_needs_pro,
        transcribe_needs_pro,
        profile_images_need_pro,
        sign_in_first ["platform"],
        no_image_posts ["input"],
        no_videos ["input"],
        expected_command,
        doctor_takes_workspace_only,
        request_needs_command,
        request_command_unsupported ["command"],
        request_media_unsupported,
        request_takes_one_payload,
        request_needs_payload,
    }

    /// A link or media job: its stage lines and why it failed.
    JobText {
        stage_detecting,
        stage_fetching_page,
        stage_fetching_post,
        stage_fetching_slideshow,
        stage_opening_thread,
        stage_opening_carousel,
        stage_downloading,
        stage_downloading_images,
        stage_downloading_slides,
        stage_reading_file,
        /// The media is here and waits for speech.
        stage_fetched,
        stage_reading_slides,
        stage_transcribing,
        stage_saving,
        stage_saving_download,
        /// The headings above the caption and above one slide's text in the saved Markdown.
        caption_heading,
        slide_heading ["slide"],
        /// What the library shows under the title of saved images.
        images_saved ["images"],
        /// A job without an output folder.
        article_needs_output_folder,
        threads_needs_output_folder,
        audio_needs_output_folder,
        social_needs_output_folder,
        carousel_needs_output_folder,
        slideshow_needs_output_folder,
        images_need_output_folder,
        no_page_text,
        download_without_media,
        download_not_kept,
        no_speech_audio,
        no_images_saved,
        carousel_no_text,
        slideshow_page_empty,
        slideshow_no_images,
        slideshow_downloads_failed,
        slideshow_incomplete ["saved", "images"],
        slideshow_no_text,
        x_page_empty,
        x_no_images,
        x_image_failed ["image", "images", "error"],
        x_no_text,
        /// The signed-out read and the signed-in retry both failed.
        x_retry_failed ["error", "retry"],
        x_signed_in_no_text,
        internal_error ["error"],
    }

    /// The job queue.
    QueueText {
        not_running,
        not_started ["error"],
        compute_not_running,
        closed,
        store_unavailable ["error"],
        in_use ["path", "error"],
        library_not_moved ["error"],
        not_restarted,
        not_stored,
        result_lost,
        already_in_queue ["job"],
    }

    /// Source sign-in and cookie import.
    AccountText {
        cookie_import_instagram_only,
        browser_import_instagram_only,
        paste_cookies_first,
        cookies_not_understood,
        browser_not_supported ["browser"],
        browser_import_failed ["browser", "error"],
        browser_not_signed_in ["browser"],
        no_cookies_imported,
        no_site_cookies ["site"],
        not_configured ["platform"],
        choose_browser,
        browser_not_found ["browser"],
        url_refused ["platform"],
        /// The app's own sign-in window.
        window_title,
        window_closed,
        not_signed_in_yet,
    }

    /// What the user pastes or adds.
    AddText {
        media_links_only,
        too_large ["bytes"],
        path_leaves_folder,
        line_too_long,
        /// The engine refused the job.
        rejected ["reason"],
        /// The title of a pasted image's job.
        image_title,
        image_empty,
        image_too_large ["bytes", "limit"],
        image_mismatch ["type"],
        paste_profile_link,
        paste_playlist_link,
    }

    /// The licence and the stored agreement.
    LicenceText {
        device_unavailable,
        unavailable,
        unreadable,
        agreement_unreadable,
        agreement_not_imported,
    }
}
