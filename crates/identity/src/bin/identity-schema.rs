fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("enrollment-review") => {
            println!(
                "{}",
                serde_json::to_string_pretty(&schemars::schema_for!(
                    memoweave_identity::enrollment_review::EnrollmentReview
                ))
                .unwrap()
            );
            return;
        }
        Some("revisions") => {
            println!(
                "{}",
                serde_json::to_string_pretty(&schemars::schema_for!(
                    memoweave_identity::revisions::IdentityRevisionContract
                ))
                .unwrap()
            );
            return;
        }
        Some("voice-control") => {
            println!(
                "{}",
                serde_json::to_string_pretty(&schemars::schema_for!(
                    memoweave_identity::lifecycle::VoiceControlContract
                ))
                .unwrap()
            );
            return;
        }
        _ => (),
    }
    if std::env::args().nth(1).as_deref() == Some("enrollment") {
        println!(
            "{}",
            serde_json::to_string_pretty(&schemars::schema_for!(
                memoweave_identity::enrollment::EnrollmentContract
            ))
            .unwrap()
        );
        return;
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&schemars::schema_for!(memoweave_identity::IdentityContract))
            .unwrap()
    );
}
