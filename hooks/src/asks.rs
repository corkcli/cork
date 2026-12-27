//! How exactly a person asks, read from their own prompts on this machine
//! for `cork eval` (score.rs); nothing here is sent. An ask that names the
//! thing to look at, the way an engineer would ("the 409 from `POST
//! /api/claim` in lease.rs once the lease expired"), leaves the agent less
//! to guess than one that does not ("the claim thing is broken"). Steering
//! credits it, as Paxel's builder report credits an ask for an exact HTTP
//! error.
//!
//! Each prompt is read two ways:
//!
//! - **anchors**: the kinds of concrete thing it names ([`KINDS`]): a file,
//!   a line, a function or type, an HTTP status or route, an error, a
//!   command or flag, a version. Only what the person typed counts: what
//!   they pasted (another agent's answer, a terminal's output) is not theirs,
//!   a screenshot's path is not a file they name, and "Next.js" is not a file.
//! - **terms**: the engineering words it uses ([`TERMS`]: race condition,
//!   idempotent, hydration…). Everyday ones (commit, push, test, bug, fix)
//!   are left out, so the words a person uses most say something.

use std::sync::OnceLock;

use regex::Regex;

/// The kinds of anchor, each with how the report names them.
pub const KINDS: [(&str, &str); 7] = [
    ("file", "files"),
    ("symbol", "functions and types"),
    ("command", "commands and flags"),
    ("error", "errors"),
    ("http", "HTTP statuses and routes"),
    ("line", "lines"),
    ("version", "versions"),
];

/// A prompt this long is an ask; a shorter one ("yes", "go on", "looks
/// good, ship it") answers the agent, and naming nothing is right for it.
pub const ASK_WORDS: usize = 8;

/// The engineering words counted, lowercase. Phrases are matched whole;
/// words common in plain English ("promise", "index", "rest", "port") and
/// product names ("cursor") are not here, nor the everyday words of the
/// work itself.
pub const TERMS: &[&str] = &[
    // concurrency and timing
    "race condition", "deadlock", "mutex", "semaphore", "atomic", "idempotent", "idempotency", "concurrency",
    "thread-safe", "backpressure", "debounce", "throttle", "throttling", "retry", "retries", "backoff", "timeout",
    "heartbeat", "polling", "long polling", "websocket", "websockets", "server-sent events", "webhook", "webhooks",
    "pub/sub", "message queue", "dead letter", "event loop", "async", "await", "callback", "coroutine", "goroutine",
    // data
    "schema", "migration", "migrations", "foreign key", "primary key", "transaction", "transactions", "rollback",
    "isolation level", "n+1", "orm", "upsert", "pagination", "sharding", "replication",
    "eventual consistency", "cache invalidation", "cache", "caching", "ttl", "memoize", "memoization", "lru",
    "serialization", "deserialize", "protobuf", "grpc", "graphql", "json schema", "sqlite", "postgres",
    "postgresql", "redis", "write-ahead log",
    // the web
    "hydration", "ssr", "ssg", "isr", "server component", "client component", "middleware", "route handler",
    "edge runtime", "serverless", "cors", "csrf", "xss", "csp", "cookie", "cookies", "same-site", "oauth", "oidc",
    "jwt", "refresh token", "access token", "pkce", "tls", "mtls", "dns", "cdn", "rate limit", "rate limiting",
    "load balancer", "reverse proxy", "http/2", "keep-alive", "content-type", "redirect", "viewport", "z-index",
    "flexbox", "css grid", "accessibility", "aria", "focus trap", "lazy load", "lazy loading", "code splitting",
    "tree shaking", "bundle size", "source map", "service worker", "localstorage", "indexeddb", "re-render",
    "rerender", "error boundary", "suspense", "prop drilling", "reducer", "useeffect", "usestate", "usememo",
    "usecallback", "useref",
    // systems and shipping
    "memory leak", "heap", "stack overflow", "garbage collection", "profiler", "flame graph", "latency",
    "throughput", "p95", "p99", "benchmark", "regression", "bisect", "stack trace", "core dump", "segfault",
    "file descriptor", "stdin", "stdout", "stderr", "exit code", "env var", "environment variable", "feature flag",
    "canary", "rollout", "blue-green", "ci", "pipeline", "flaky", "fixture", "fixtures", "snapshot test",
    "integration test", "unit test", "end-to-end", "e2e", "type checker", "typecheck", "linter", "lint", "refactor",
    "dead code", "monorepo", "dependency", "dependencies", "semver", "lockfile", "docker", "container", "kubernetes",
    "cron", "queue", "worker", "daemon", "socket", "tcp", "udp", "ipc", "rpc", "sandbox",
    // security
    "hmac", "hash", "checksum", "nonce", "encryption", "e2ee", "post-quantum", "ml-kem", "x25519", "ed25519",
    "rfc", "api key", "least privilege",
    // languages and types
    "generics", "trait", "interface", "enum", "closure", "borrow checker", "null", "undefined", "nan",
    "off-by-one", "overflow", "regex", "utf-8", "unicode", "encoding", "timezone", "utc", "epoch", "invariant",
    "edge case", "side effect", "pure function", "immutable", "ast", "parser", "tokenizer", "codegen", "compiler",
];

/// What one prompt names: the kinds of anchor (from [`KINDS`]) and the
/// terms (from [`TERMS`]), each once.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Ask {
    pub anchors: Vec<&'static str>,
    pub terms: Vec<&'static str>,
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("a valid pattern"))
}

/// Libraries named like files ("Next.js"), and brands spelled like types
/// ("GitHub"): the name of a thing everyone uses, not of something in the code.
const NOT_FILES: &[&str] = &["next", "node", "vue", "nuxt", "express", "three", "d3", "chart", "react", "ember", "backbone", "socket", "alpine", "solid", "nest", "angular", "p5"];
const NOT_TYPES: &[&str] = &[
    "GitHub", "GitLab", "PostHog", "JavaScript", "TypeScript", "YouTube", "LinkedIn", "WordPress", "PayPal", "MacBook",
    "OpenAI", "DevOps", "WhatsApp", "TikTok", "PowerPoint", "CloudFlare", "Cloudflare", "DigitalOcean", "StackOverflow",
    "HubSpot", "SoundCloud", "FaceTime", "AirDrop", "AirPods", "OneDrive", "SharePoint", "DeepSeek", "OpenRouter",
    "FedEx", "WeChat", "PlayStation", "QuickBooks", "McDonald", "SpaceX", "MongoDB", "MySQL", "GraphQL", "PostgreSQL",
];

fn names_file(text: &str) -> bool {
    static FILE: OnceLock<Regex> = OnceLock::new();
    let file = re(&FILE, r"(?i)(?:^|[\s(`'\x22\[])((?:[\w.@~-]+/)*([\w-]+)\.(rs|ts|tsx|js|jsx|mjs|cjs|py|go|rb|java|kt|swift|c|h|cc|cpp|hpp|cs|php|scala|sql|sh|zsh|bash|toml|ya?ml|jsonc?|md|mdx|css|scss|html|vue|svelte|lock|env|ini|cfg|conf|proto|graphql|tf|gradle|xml|exs?|dart|lua|zig))\b");
    file.captures_iter(text).any(|caps| {
        let stem = caps.get(2).map_or("", |m| m.as_str()).to_lowercase();
        let ext = caps.get(3).map_or("", |m| m.as_str()).to_lowercase();
        !(ext == "js" && NOT_FILES.contains(&stem.as_str()))
    })
}

fn names_symbol(text: &str) -> bool {
    static CODE: OnceLock<Regex> = OnceLock::new();
    static SNAKE: OnceLock<Regex> = OnceLock::new();
    static CAMEL: OnceLock<Regex> = OnceLock::new();
    static CALL: OnceLock<Regex> = OnceLock::new();
    static PASCAL: OnceLock<Regex> = OnceLock::new();
    // in backticks, a call (`save()`), a path (`Store::get`), snake_case or
    // camelCase; PascalCase with two humps, unless it is a brand
    re(&CODE, r"`[^`\n]{2,80}`").is_match(text)
        || re(&CALL, r"\b[A-Za-z_]\w*(?:\(\)|::[A-Za-z_]\w*)").is_match(text)
        || re(&SNAKE, r"\b[a-z][a-z0-9]*(?:_[a-z0-9]+)+\b").is_match(text)
        || re(&CAMEL, r"\b[a-z]{2,}[a-z0-9]*[A-Z][A-Za-z0-9]*\b").is_match(text)
        // (an error's class is an error, names_error's)
        || re(&PASCAL, r"\b[A-Z][a-z0-9]+(?:[A-Z][a-z0-9]+)+\b").find_iter(text)
            .map(|m| m.as_str())
            .any(|name| !NOT_TYPES.contains(&name) && !name.ends_with("Error") && !name.ends_with("Exception"))
}

fn names_command(text: &str) -> bool {
    static PROGRAM: OnceLock<Regex> = OnceLock::new();
    static FLAG: OnceLock<Regex> = OnceLock::new();
    // a program that is only ever a program, then its subcommand; the ones
    // that are also words ("make sure", "go to", "the node canvas") only
    // with a subcommand of theirs or a flag
    re(&PROGRAM, r"(?i)(?:^|[\s(`$])(?:(?:npm|pnpm|yarn|npx|bunx?|cargo|kubectl|curl|wget|pipx?|deno|brew|psql|sqlite3|redis-cli|railway|vercel|terraform|rustc|rustup|tsc|eslint|prettier|pytest|jest|vitest|rsync|jq|xcodebuild|gradle|mvn|dotnet|gcloud|wrangler|heroku|launchctl|systemctl)\s+-{0,2}[a-z][\w:.-]*|git\s+(?:status|log|diff|show|add|commit|push|pull|fetch|rebase|merge|cherry-pick|checkout|switch|branch|stash|reset|revert|tag|worktree|bisect|blame|clone|remote|restore|config|rev-parse|reflog|apply|clean)\b|gh\s+(?:pr|run|api|issue|release|repo|workflow)\b|docker\s+(?:build|run|compose|exec|ps|logs|push|pull)\b|python3?\s+(?:-[mc]\b|[\w./-]+\.py\b)|node\s+(?:--?[a-z]|[\w./-]+\.[mc]?[jt]s\b)|make\s+(?:test|build|install|clean|lint|dev|all)\b|go\s+(?:test|build|run|vet|mod)\b|cork\s+(?:eval|login|handoff|land|merge|prs|message|scip|explore|setup|local|status)\b|claude\s+-p\b|codex\s+exec\b|(?:grep|rg|sed|awk|tar|ssh|aws|helm|uv|swift)\s+-{1,2}\w)").is_match(text)
        || re(&FLAG, r"(?:^|\s)--[a-z][a-z0-9]+(?:-[a-z0-9]+)*\b").is_match(text)
}

fn names_error(text: &str) -> bool {
    static NAMED: OnceLock<Regex> = OnceLock::new();
    static SAID: OnceLock<Regex> = OnceLock::new();
    re(&NAMED, r"\b(?:[A-Z][A-Za-z]*(?:Error|Exception)|E(?:NOENT|ACCES|PERM|EXIST|CONNREFUSED|CONNRESET|TIMEDOUT|ADDRINUSE|NOTFOUND|PIPE|NOSPC|MFILE)|E0\d{3}|TS\d{4}|SIG(?:KILL|TERM|SEGV|INT|ABRT|PIPE))\b").is_match(text)
        || re(&SAID, r"(?i)\b(?:panic(?:ked|s)?|segfault|segmentation fault|stack ?trace|traceback|null pointer|nil pointer|undefined is not|cannot read propert(?:y|ies)|deadlock(?:ed)?|out of memory|oom-?killed|exit (?:code|status) \d+|exited with \d+)").is_match(text)
}

fn names_http(text: &str) -> bool {
    static STATUS: OnceLock<Regex> = OnceLock::new();
    static SAID_STATUS: OnceLock<Regex> = OnceLock::new();
    static ROUTE: OnceLock<Regex> = OnceLock::new();
    // a status by its number, with a word that makes it one ("a 404",
    // "returns 500", "the 409 from"), or by its name; a method and a path;
    // an /api/ route
    re(&STATUS, r"(?i)\b(?:(?:http|status(?: code)?|returns?|returned|returning|got(?: an?)?|throws?|responds?(?: with)?|answers?(?: with)?|an?)\s+[1-5]\d{2}\b|[1-5]\d{2}\s+(?:errors?|status|responses?|code|from|on|when|instead|page))").is_match(text)
        || re(&SAID_STATUS, r"(?i)\b(?:internal server error|bad request|too many requests|bad gateway|service unavailable|gateway timeout|method not allowed|unprocessable entity)\b").is_match(text)
        || re(&ROUTE, r"(?:\b(?:GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS)\s+/|(?:^|[\s(`])/api/[\w/{}:.-]+)").is_match(text)
}

fn names_line(text: &str) -> bool {
    static LINE: OnceLock<Regex> = OnceLock::new();
    re(&LINE, r"(?i)(?:\.\w{1,5}:\d+\b|\blines? \d+\b|\bL\d+\b)").is_match(text)
}

fn names_version(text: &str) -> bool {
    static VERSION: OnceLock<Regex> = OnceLock::new();
    // "v136", "react@18.3.1", "version 2.4"; a bare "9.09.33" is as often a time
    re(&VERSION, r"(?i)(?:\bv\d+(?:\.\d+){0,2}\b|@\d+\.\d+\.\d+\b|\bversion \d+(?:\.\d+)+\b)").is_match(text)
}

fn terms_re() -> &'static Regex {
    static TERMS_RE: OnceLock<Regex> = OnceLock::new();
    TERMS_RE.get_or_init(|| {
        // longest first, so "cache invalidation" wins over "cache"
        let mut terms: Vec<&str> = TERMS.to_vec();
        terms.sort_by_key(|t| std::cmp::Reverse(t.len()));
        let body: Vec<String> = terms.iter().map(|t| regex::escape(t)).collect();
        Regex::new(&format!(r"(?i)(?:^|[^\w-])({})(?:$|[^\w-])", body.join("|"))).expect("a valid pattern")
    })
}

/// What `text` names, and the engineering words it uses.
pub fn read(text: &str) -> Ask {
    static PASTED: OnceLock<Regex> = OnceLock::new();
    // what was pasted in (Claude Code's <pasted_content> blocks), and a
    // screenshot or a download dragged in: neither is the person's words
    let text = re(&PASTED, r"(?is)<pasted_content[^>]*>.*?(?:</pasted_content>|$)|'[^'\n]*(?:/var/folders/|TemporaryItems)[^'\n]*'|\S*(?:/var/folders/|TemporaryItems)\S*|\S+\.(?:png|jpe?g|gif|webp|heic|pdf|mov|mp4)\b")
        .replace_all(text, " ");
    let text = text.as_ref();
    let checks: [(&'static str, fn(&str) -> bool); 7] = [
        ("file", names_file),
        ("symbol", names_symbol),
        ("command", names_command),
        ("error", names_error),
        ("http", names_http),
        ("line", names_line),
        ("version", names_version),
    ];
    let anchors = checks.iter().filter(|(_, named)| named(text)).map(|(kind, _)| *kind).collect();
    let mut terms: Vec<&'static str> = Vec::new();
    // a match leaves the character after it unread: step back over it so
    // two terms a space apart are both seen
    let found = terms_re();
    let mut at = 0;
    while let Some(caps) = found.captures_at(text, at) {
        let Some(m) = caps.get(1) else { break };
        let said = m.as_str().to_lowercase();
        if let Some(term) = TERMS.iter().find(|t| **t == said) {
            if !terms.contains(term) {
                terms.push(*term);
            }
        }
        at = m.end();
    }
    Ask { anchors, terms }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<&'static str> {
        read(text).anchors
    }

    #[test]
    fn an_engineers_ask_names_the_thing() {
        let ask = read("the 409 from POST /api/claim in lease.rs:88 once the lease expired; `claim_lease()` should retry with backoff");
        for kind in ["file", "symbol", "http", "line"] {
            assert!(ask.anchors.contains(&kind), "{kind} in {:?}", ask.anchors);
        }
        assert_eq!(ask.terms, vec!["retry", "backoff"]);
    }

    #[test]
    fn a_vague_ask_names_nothing() {
        assert!(kinds("the claim thing is broken again, can you make sure it works and go fix it").is_empty());
        assert!(kinds("make it look nicer and less flashy, like the rest of the site").is_empty());
    }

    #[test]
    fn http_statuses_are_read_with_the_words_that_make_them_one() {
        assert_eq!(kinds("it returns 500 when the token expired"), vec!["http"]);
        assert_eq!(kinds("we get a 404 on the docs page"), vec!["http"]);
        assert_eq!(kinds("why is this a bad gateway now"), vec!["http"]);
        // a number that is not a status
        assert!(kinds("we have 100 hours left and 250 users").is_empty());
    }

    #[test]
    fn files_are_code_not_screenshots_or_libraries() {
        assert_eq!(kinds("open nextjs-app/src/app/dashboard/menu.tsx"), vec!["file"]);
        assert!(kinds("look at /var/folders/vl/bc7/T/TemporaryItems/NSIRD_screencaptureui_JIS3IT/Screenshot.png").is_empty());
        assert!(kinds("here is what it said: <pasted_content id=\"b5a0\">TypeError at lease.rs:88 from `claim()`</pasted_content> thoughts?").is_empty());
        assert!(kinds("too close: '/var/folders/vl/bc7/T/TemporaryItems/NSIRD_screencaptureui_xWxaen/Screenshot 2026-12-26 at 9.10.44 PM.png'").is_empty());
        assert!(!kinds("we moved the site to Next.js and Node.js").contains(&"file"));
    }

    #[test]
    fn symbols_are_code_not_brands() {
        assert_eq!(kinds("why does shownBranch fall back"), vec!["symbol"]);
        assert_eq!(kinds("rename api_set_trunk"), vec!["symbol"]);
        assert_eq!(kinds("MemberFilter should keep the branch"), vec!["symbol"]);
        assert!(kinds("post it on GitHub and check PostHog and YouTube").is_empty());
        assert!(kinds("my iPhone shows it").is_empty());
    }

    #[test]
    fn commands_are_programs_not_words() {
        assert_eq!(kinds("run cargo test and tell me what fails"), vec!["command"]);
        assert_eq!(kinds("does git rebase lose it"), vec!["command"]);
        assert_eq!(kinds("pass it --no-fail-fast"), vec!["command"]);
        assert!(kinds("make sure you go to the node canvas and git it done").is_empty());
    }

    #[test]
    fn errors_are_read_by_name() {
        assert_eq!(kinds("it throws a TypeError in the hook"), vec!["error"]);
        assert_eq!(kinds("the build dies with ENOSPC"), vec!["error"]);
        assert_eq!(kinds("it panicked on the second call"), vec!["error"]);
    }

    #[test]
    fn versions_say_which_build() {
        assert_eq!(kinds("ship it as hooks v136"), vec!["version"]);
        assert_eq!(kinds("pin react@18.3.1"), vec!["version"]);
        assert!(kinds("it was 9.09.33 when it broke").is_empty());
    }

    #[test]
    fn terms_are_whole_and_counted_once() {
        let ask = read("a race condition in the cache: cache invalidation on every re-render, then the cache again");
        assert_eq!(ask.terms, vec!["race condition", "cache", "cache invalidation", "re-render"]);
        // a word inside another is not the term ("cached" is not "cache")
        assert!(read("it cached nothing and the citizens left").terms.is_empty());
        // everyday words of the work are not counted
        assert!(read("commit, push, fix the bug and test it").terms.is_empty());
    }
}
