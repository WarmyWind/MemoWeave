fn main() {
    if std::env::args().nth(1).as_deref() == Some("text") {
        println!(
            "{}",
            serde_json::to_string_pretty(&schemars::schema_for!(
                memoweave_capture_screen_windows::text_diff::ScreenTextDocument
            ))
            .unwrap()
        );
        return;
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&schemars::schema_for!(
            memoweave_capture_screen_windows::ScreenObservation
        ))
        .unwrap()
    )
}
