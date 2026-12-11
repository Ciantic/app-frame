//! Compile-time guarantees: missing middleware / dependencies fail to compile.

#[test]
fn missing_middleware_does_not_compile() {
    let cases = trybuild::TestCases::new();

    cases.compile_fail("tests/ui/fail_*.rs");
}
