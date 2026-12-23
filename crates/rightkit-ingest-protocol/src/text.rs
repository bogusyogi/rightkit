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
    }

    /// The iCloud sync state.
    SyncText {
        unavailable,
        /// A build without CloudKit.
        mac_only,
        answer_not_relayed ["error"],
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
}
