use rightkit_dictation_text_pipeline::host::{configure, HostSetup};
use rightkit_dictation_text_pipeline::l3_cleanup::{wire_identity, WireIdentity};
use rightkit_dictation_text_pipeline::settings::DiskSettingsOptions;
use rightkit_dictation_text_pipeline::vocabulary::ProductTerms;
use rightkit_text_polish::text_pipeline::BrandHomophones;

fn setup(root: &std::path::Path) -> HostSetup {
    HostSetup {
        app_data_root: root.to_path_buf(),
        app_data_dir_name: "SampleApp",
        disk_settings: DiskSettingsOptions::new(rightkit_app_settings::Schema::new("sample", 1)),
        product_terms: ProductTerms {
            built_in: &["Sample"],
            core: &["Sample"],
        },
        wire_identity: WireIdentity {
            user_agent: "sample/1",
            prompt_version_header: "X-Sample-Prompt-Version",
            diagnostic_prefix: "SAMPLE=",
        },
        brand_homophones: BrandHomophones {
            brand: "Sample",
            phrases: &[],
            context_terms: &[],
        },
    }
}

#[test]
fn setup_installs_the_values_and_refuses_a_second_data_root() {
    let root = std::env::temp_dir().join("rightkit-host-setup-test");
    configure(setup(&root));
    configure(setup(&root));
    assert_eq!(wire_identity().user_agent, "sample/1");
    assert!(std::panic::catch_unwind(|| configure(setup(&root.join("other")))).is_err());
}
