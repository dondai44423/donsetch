//! Standalone units for the edit loop. Keep the original module paths, tests
//! and implementations. No substitutes for product types or services.
#![cfg(test)]

#[path = "../../src/crawl"]
pub mod crawl {
    pub mod frontier;
}

#[path = "../../src/extract"]
pub mod extract {
    #[allow(dead_code, reason = "the product view consumes the matched offsets")]
    pub mod amount;
    pub mod charset;
    pub mod language;
    pub mod math;
    pub mod metadata;
    pub mod nesting;
    pub mod quality;
}

#[path = "../../src/fetch"]
pub mod fetch {
    #[allow(dead_code, reason = "the product fetcher consumes the grid plan")]
    pub mod pricing;
}

#[path = "../../src/search"]
pub mod search {
    pub mod lang;
}

#[path = "../../src/cli"]
pub mod cli {
    pub mod mcp_setup {
        pub mod harnesses;
    }
}
