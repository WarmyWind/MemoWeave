fn main() {
    if std::env::args().nth(1).as_deref() == Some("project-reviews") {
        println!(
            "{}",
            serde_json::to_string_pretty(&schemars::schema_for!(
                memoweave_understanding::project_reviews::ProjectReviewContract
            ))
            .unwrap()
        );
        return;
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&schemars::schema_for!(
            memoweave_understanding::outcomes::WorkEventRecord
        ))
        .unwrap()
    );
}
