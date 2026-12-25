use super::CacheUsageReport;
use crate::agent::request_builder::{
    ModelRequestMetadata, PromptMessage, PromptMessageOrigin, TestRequestBuilderInput,
    build_test_request,
};

#[test]
fn cache_reports_keep_prefix_estimates_separate_from_provider_hits() {
    let stable = PromptMessage::system("stable instructions");
    let volatile = PromptMessage::developer_with_origin("clock", PromptMessageOrigin::RuntimeClock);
    for (prelude, boundary, prefix_len) in [
        (vec![stable.clone()], None, 1),
        (vec![volatile.clone()], Some(0), 0),
        (vec![stable, volatile], Some(1), 1),
    ] {
        let build = build_test_request(TestRequestBuilderInput {
            model_id: "gpt-test",
            model: ModelRequestMetadata {
                context_window: Some(8192),
                max_output_tokens: Some(256),
                ..Default::default()
            },
            prelude: &prelude,
            history: &[],
            protected_start_index: 0,
            tools: &[],
        })
        .unwrap();
        let tokens = build.prompt_plan.token_report();
        let report = CacheUsageReport::from_build(&build);
        assert_eq!(tokens.first_volatile_index, boundary);
        assert_eq!(report.stable_prefix_segments, prefix_len);
        assert_eq!(
            report.cacheable_prefix_tokens,
            tokens.cacheable_prefix_tokens
        );
        assert_eq!(report.actual_cached_tokens, None);
        for actual in [0, 77] {
            let observed = report.with_actual_cached_tokens(actual);
            assert_eq!(observed.actual_cached_tokens, Some(actual));
            assert_eq!(
                observed.cacheable_prefix_tokens,
                report.cacheable_prefix_tokens
            );
            assert_eq!(observed.stable_prompt_tokens, report.stable_prompt_tokens);
        }
    }
}
