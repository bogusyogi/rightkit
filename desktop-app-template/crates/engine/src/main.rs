fn main() {
    rightapp_engine::run_with_data(
        std::env::args().skip(1).collect(),
        rightapp_protocol::app_data_root,
    );
}
