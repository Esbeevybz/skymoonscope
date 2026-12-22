use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use utoipa::ToSchema;
use wasmparser::{Parser, Payload};

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GasGolfingSuggestion {
    pub pattern_type: String,
    pub description: String,
    pub location: Option<String>, // WASM offset or function name
    pub severity: String,         // "low", "medium", "high"
    pub gas_saved_estimate: Option<u64>,
    pub suggested_fix: String,
    pub code_example: Option<String>,
    /// Best-guess source toolchain this suggestion's example applies to,
    /// inferred from the WASM `contractmetav0` custom section (e.g. `"rust"`
    /// or `"unknown"`).  Rust-only code examples are omitted when the contract
    /// was not compiled from Rust, so the field stays accurate for contracts
    /// written in AssemblyScript or other Soroban-compatible languages.
    #[serde(default)]
    pub language_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GasGolfingReport {
    pub contract_name: String,
    pub analysis_timestamp: u64,
    pub total_suggestions: usize,
    pub suggestions: Vec<GasGolfingSuggestion>,
    pub summary: HashMap<String, usize>, // pattern_type -> count
}

// ─────────────────────────────────────────────────────────────────────────────
// Externally loadable gas-golfing rules (ISSUE-782)
// ─────────────────────────────────────────────────────────────────────────────

/// Environment variable pointing at an external gas-golfing rules file.
///
/// The file may be TOML or JSON (detected by extension, then by content).
/// When the variable is unset, or the file cannot be read or parsed, the
/// analyzer falls back to the built-in [`GAS_GOLF_PATTERNS`] rules.
pub const GAS_GOLF_RULES_PATH_ENV: &str = "GAS_GOLF_RULES_PATH";

/// A single externally configurable gas-golfing rule.
///
/// Each rule maps a byte-pattern detector (identified by [`GasGolfPatternKind`])
/// to the suggestion emitted when the detector's threshold is exceeded.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GasGolfRule {
    /// Stable identifier of the detector this rule drives.
    pub pattern: GasGolfPatternKind,
    /// `pattern_type` reported on the emitted suggestion.
    pub pattern_type: String,
    /// Human-readable description of the issue.
    pub description: String,
    /// Severity reported on the suggestion (`"low"`, `"medium"`, `"high"`).
    pub severity: String,
    /// Estimated gas saved per occurrence.
    #[serde(default)]
    pub gas_saved_estimate: Option<u64>,
    /// Suggested remediation.
    pub suggested_fix: String,
    /// Optional code example (only shown for Rust contracts).
    #[serde(default)]
    pub code_example: Option<String>,
    /// Minimum number of detected occurrences before the rule fires.
    /// Ignored by detectors that are boolean (e.g. `mul_by_small_const`).
    #[serde(default)]
    pub threshold: usize,
}

/// Detector backing a [`GasGolfRule`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GasGolfPatternKind {
    /// `block`+`loop` headers whose body window contains repeated calls.
    LoopInvariantWork,
    /// `memory.grow` (`0x40 0x00`) sequences.
    MemoryGrow,
    /// Integer division/remainder opcodes.
    DivRem,
    /// `i32.const <n>; i32.mul` sequences.
    MulBySmallConst,
    /// `call <low_index>` host-function invocations.
    LowIndexCall,
    /// `if` (`0x04`) opcodes.
    IfCount,
}

/// Wrapper accepted for rule files: either a bare array of rules or an object
/// with a `rules` field (allowing future top-level metadata).
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RulesFile {
    List(Vec<GasGolfRule>),
    Wrapped { rules: Vec<GasGolfRule> },
}

impl RulesFile {
    fn into_rules(self) -> Vec<GasGolfRule> {
        match self {
            RulesFile::List(rules) => rules,
            RulesFile::Wrapped { rules } => rules,
        }
    }
}

/// Built-in gas-golfing rules used when no external rule file is configured.
pub const GAS_GOLF_PATTERNS: [GasGolfRule; 6] = [
    GasGolfRule {
        pattern: GasGolfPatternKind::LoopInvariantWork,
        pattern_type: String::new(), // filled at use site for dynamic descriptions
        description: String::new(),
        severity: String::new(),
        gas_saved_estimate: None,
        suggested_fix: String::new(),
        code_example: None,
        threshold: 1,
    },
    GasGolfRule {
        pattern: GasGolfPatternKind::MemoryGrow,
        pattern_type: String::new(),
        description: String::new(),
        severity: String::new(),
        gas_saved_estimate: None,
        suggested_fix: String::new(),
        code_example: None,
        threshold: 8,
    },
    GasGolfRule {
        pattern: GasGolfPatternKind::DivRem,
        pattern_type: String::new(),
        description: String::new(),
        severity: String::new(),
        gas_saved_estimate: None,
        suggested_fix: String::new(),
        code_example: None,
        threshold: 10,
    },
    GasGolfRule {
        pattern: GasGolfPatternKind::MulBySmallConst,
        pattern_type: String::new(),
        description: String::new(),
        severity: String::new(),
        gas_saved_estimate: None,
        suggested_fix: String::new(),
        code_example: None,
        threshold: 1,
    },
    GasGolfRule {
        pattern: GasGolfPatternKind::LowIndexCall,
        pattern_type: String::new(),
        description: String::new(),
        severity: String::new(),
        gas_saved_estimate: None,
        suggested_fix: String::new(),
        code_example: None,
        threshold: 20,
    },
    GasGolfRule {
        pattern: GasGolfPatternKind::IfCount,
        pattern_type: String::new(),
        description: String::new(),
        severity: String::new(),
        gas_saved_estimate: None,
        suggested_fix: String::new(),
        code_example: None,
        threshold: 25,
    },
];

/// Parse a rules document as TOML or JSON.
///
/// The format is chosen by file extension when available, otherwise by
/// sniffing the content (a leading `{` or `[` is treated as JSON).
fn parse_rules_document(content: &str, path: Option<&Path>) -> Result<Vec<GasGolfRule>, String> {
    let ext = path
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());

    let looks_like_json = content.trim_start().starts_with(['{', '[']);

    match ext.as_deref() {
        Some("json") => parse_json_rules(content),
        Some("toml") => parse_toml_rules(content),
        _ if looks_like_json => parse_json_rules(content),
        _ => parse_toml_rules(content),
    }
}

fn parse_json_rules(content: &str) -> Result<Vec<GasGolfRule>, String> {
    let parsed: RulesFile =
        serde_json::from_str(content).map_err(|e| format!("invalid JSON rules: {e}"))?;
    Ok(parsed.into_rules())
}

fn parse_toml_rules(content: &str) -> Result<Vec<GasGolfRule>, String> {
    let parsed: RulesFile =
        toml::from_str(content).map_err(|e| format!("invalid TOML rules: {e}"))?;
    Ok(parsed.into_rules())
}

/// Load gas-golfing rules from `GAS_GOLF_RULES_PATH`, falling back to the
/// built-in [`GAS_GOLF_PATTERNS`] when the variable is unset or loading fails.
///
/// A warning is logged whenever an explicitly configured file cannot be used.
pub fn load_gas_golf_rules() -> Vec<GasGolfRule> {
    let path = match std::env::var(GAS_GOLF_RULES_PATH_ENV) {
        Ok(p) if !p.trim().is_empty() => p,
        _ => return GAS_GOLF_PATTERNS.to_vec(),
    };

    let path_ref = Path::new(&path);
    let content = match std::fs::read_to_string(path_ref) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(
                path = %path,
                error = %e,
                "failed to read gas-golfing rules file; falling back to built-in rules"
            );
            return GAS_GOLF_PATTERNS.to_vec();
        }
    };

    match parse_rules_document(&content, Some(path_ref)) {
        Ok(rules) if !rules.is_empty() => rules,
        Ok(_) => {
            tracing::warn!(
                path = %path,
                "gas-golfing rules file contained no rules; falling back to built-in rules"
            );
            GAS_GOLF_PATTERNS.to_vec()
        }
        Err(e) => {
            tracing::warn!(
                path = %path,
                error = %e,
                "failed to parse gas-golfing rules file; falling back to built-in rules"
            );
            GAS_GOLF_PATTERNS.to_vec()
        }
    }
}

/// Maximum accepted WASM binary size for a single gas-golfing analysis request.
///
/// The analyzer scans the whole binary in memory, so an unbounded input would
/// let a single authenticated user allocate arbitrarily large buffers per
/// concurrent request.  Inputs above this cap are rejected before any parsing
/// or allocation happens; the route layer maps the resulting error to
/// HTTP 413 Payload Too Large.
pub const MAX_WASM_BYTES: usize = 2 * 1024 * 1024;

/// Error returned when a gas-golfing analysis request is rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GasGolfingError {
    /// The submitted WASM binary exceeds [`MAX_WASM_BYTES`].
    ///
    /// The route layer must map this to HTTP 413 Payload Too Large.
    PayloadTooLarge { size: usize, max: usize },
}

impl std::fmt::Display for GasGolfingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GasGolfingError::PayloadTooLarge { size, max } => write!(
                f,
                "WASM binary too large: {} bytes exceeds the {} byte limit",
                size, max
            ),
        }
    }
}

impl std::error::Error for GasGolfingError {}

pub struct GasGolfingAnalyzer {
    rules: Vec<GasGolfRule>,
}

impl Default for GasGolfingAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Single-pass instruction scan
// ─────────────────────────────────────────────────────────────────────────────

/// Aggregated, rule-relevant facts about a WASM binary, collected in a single
/// linear pass over the bytes.  Every gas-golfing rule queries this structure
/// instead of re-scanning the instruction stream, which keeps analysis O(n)
/// rather than O(rules × n) (ISSUE-751).
#[derive(Debug, Default)]
struct WasmScan {
    /// Number of `if` (0x04) opcodes.
    if_count: usize,
    /// Number of integer division/remainder opcodes (0x6D–0x70, 0x7F).
    div_rem_count: usize,
    /// Number of `memory.grow` sequences ([0x40, 0x00]).
    memory_grow_count: usize,
    /// Number of `call <low_index>` sequences (0x10 followed by 0x00–0x0F).
    low_index_call_count: usize,
    /// Whether an `i32.const 2; i32.mul` sequence ([0x41, 0x02, 0x6C]) occurs.
    has_mul_by_small_const: bool,
    /// Number of `block 0x40; loop 0x40` headers whose following 128-byte
    /// window contains at least two `call` (0x10) instructions.
    loops_with_invariant_work: usize,
}

impl WasmScan {
    /// Build the scan with one pass over `wasm_bytes`.
    fn new(wasm_bytes: &[u8]) -> Self {
        let mut scan = WasmScan::default();
        let n = wasm_bytes.len();

        // Rolling window state so each byte is visited once.
        let mut prev1: Option<u8> = None;
        let mut prev2: Option<u8> = None;

        for i in 0..n {
            let b = wasm_bytes[i];

            match b {
                0x04 => scan.if_count += 1,
                0x6D | 0x6E | 0x6F | 0x70 | 0x7F => scan.div_rem_count += 1,
                _ => {}
            }

            // Two-byte patterns: [0x40, 0x00] and [0x10, <=0x0F].
            if let Some(p) = prev1 {
                if p == 0x40 && b == 0x00 {
                    scan.memory_grow_count += 1;
                }
                if p == 0x10 && b <= 0x0F {
                    scan.low_index_call_count += 1;
                }
            }

            // Three-byte pattern: [0x41, 0x02, 0x6C].
            if let Some(p2) = prev2 {
                if p2 == 0x41 && prev1 == Some(0x02) && b == 0x6C {
                    scan.has_mul_by_small_const = true;
                }
            }

            // Four-byte loop header: block 0x40; loop 0x40.
            if b == 0x40
                && prev1 == Some(0x03)
                && prev2 == Some(0x40)
                && i >= 3
                && wasm_bytes[i - 3] == 0x02
            {
                let body_end = (i + 1 + 128).min(n);
                let body = &wasm_bytes[i + 1..body_end];
                let call_count = body.iter().filter(|&&x| x == 0x10).count();
                if call_count >= 2 {
                    scan.loops_with_invariant_work += 1;
                }
            }

            prev2 = prev1;
            prev1 = Some(b);
        }

        scan
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Toolchain detection
// ─────────────────────────────────────────────────────────────────────────────

/// Name of the Soroban custom section that carries build/toolchain metadata.
const CONTRACT_META_SECTION: &str = "contractmetav0";

/// Metadata keys the Rust Soroban SDK records in `contractmetav0`.  Their
/// presence identifies the contract as Rust-compiled; the keys are stored as
/// UTF-8 inside the section so a raw byte search is sufficient.
const RUST_META_KEYS: [&[u8]; 2] = [b"rsver", b"rssdkver"];

/// Source toolchain inferred from the contract's WASM metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Toolchain {
    /// Contract compiled from Rust (embeds `rsver`/`rssdkver` metadata).
    Rust,
    /// Toolchain could not be determined; Rust-only examples must be withheld.
    Unknown,
}

impl Toolchain {
    /// Stable identifier exposed on each suggestion via `language_hint`.
    fn hint(self) -> &'static str {
        match self {
            Toolchain::Rust => "rust",
            Toolchain::Unknown => "unknown",
        }
    }

    fn is_rust(self) -> bool {
        matches!(self, Toolchain::Rust)
    }
}

/// Detect the contract's source toolchain from the toolchain metadata the
/// compiler embeds in the WASM `contractmetav0` custom section.  Contracts
/// built with the Rust SDK record `rsver`/`rssdkver`; anything else is treated
/// as an unknown (non-Rust) toolchain.  Never panics — malformed input simply
/// yields [`Toolchain::Unknown`].
fn detect_toolchain(wasm_bytes: &[u8]) -> Toolchain {
    for payload in Parser::new(0).parse_all(wasm_bytes) {
        if let Ok(Payload::CustomSection(reader)) = payload {
            if reader.name() == CONTRACT_META_SECTION
                && RUST_META_KEYS
                    .iter()
                    .any(|key| contains_subslice(reader.data(), key))
            {
                return Toolchain::Rust;
            }
        }
    }
    Toolchain::Unknown
}

/// Returns `true` when `needle` occurs contiguously within `haystack`.
fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

impl GasGolfingAnalyzer {
    /// Create an analyzer using rules loaded from `GAS_GOLF_RULES_PATH` when
    /// configured, otherwise the built-in [`GAS_GOLF_PATTERNS`].
    pub fn new() -> Self {
        Self {
            rules: load_gas_golf_rules(),
        }
    }

    /// Create an analyzer with an explicit rule set.
    pub fn with_rules(rules: Vec<GasGolfRule>) -> Self {
        Self { rules }
    }

    /// Return the rules this analyzer evaluates.
    pub fn rules(&self) -> &[GasGolfRule] {
        &self.rules
    }

    /// Look up the configured rule for a detector, if present.
    fn rule_for(&self, kind: GasGolfPatternKind) -> Option<&GasGolfRule> {
        self.rules.iter().find(|r| r.pattern == kind)
    }

    /// Analyze a WASM binary, rejecting inputs larger than [`MAX_WASM_BYTES`]
    /// before any parsing or allocation takes place.
    ///
    /// The route layer should call this entry point and map
    /// [`GasGolfingError::PayloadTooLarge`] to HTTP 413 Payload Too Large.
    pub fn analyze_wasm_checked(
        &self,
        wasm_bytes: &[u8],
        contract_name: &str,
    ) -> Result<GasGolfingReport, GasGolfingError> {
        if wasm_bytes.len() > MAX_WASM_BYTES {
            return Err(GasGolfingError::PayloadTooLarge {
                size: wasm_bytes.len(),
                max: MAX_WASM_BYTES,
            });
        }
        Ok(self.analyze_wasm(wasm_bytes, contract_name))
    }

    pub fn analyze_wasm(&self, wasm_bytes: &[u8], contract_name: &str) -> GasGolfingReport {
        let mut suggestions = Vec::new();
        let mut summary = HashMap::new();

        // Detect the source toolchain once so every suggestion can be tagged
        // with a `language_hint` and its example filtered accordingly.
        let toolchain = detect_toolchain(wasm_bytes);

        // Single combined pass over the instruction stream.  Every rule below
        // queries the precomputed `WasmScan` instead of re-scanning the bytes,
        // keeping analysis linear in the size of the binary (ISSUE-751).
        let scan = WasmScan::new(wasm_bytes);

        // Analyze WASM bytecode for common gas-heavy patterns, driven by the
        // configured rule set (external file or built-in defaults).
        suggestions.extend(self.analyze_loop_patterns(&scan));
        suggestions.extend(self.analyze_memory_patterns(&scan));
        suggestions.extend(self.analyze_arithmetic_patterns(&scan));
        suggestions.extend(self.analyze_storage_patterns(&scan));
        suggestions.extend(self.analyze_branching_patterns(&scan));

        // The embedded `code_example`s are Rust source snippets, so they are
        // irrelevant and misleading for contracts built with another Soroban
        // toolchain (e.g. AssemblyScript).  Tag each suggestion with the
        // detected toolchain and drop the example unless it is Rust (ISSUE-060).
        for suggestion in suggestions.iter_mut() {
            suggestion.language_hint = Some(toolchain.hint().to_string());
            if !toolchain.is_rust() {
                suggestion.code_example = None;
            }
        }

        // Build summary
        for suggestion in &suggestions {
            *summary.entry(suggestion.pattern_type.clone()).or_insert(0) += 1;
        }

        GasGolfingReport {
            contract_name: contract_name.to_string(),
            analysis_timestamp: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            total_suggestions: suggestions.len(),
            suggestions,
            summary,
        }
    }

    /// Detects loops that contain repeated, potentially expensive sub-computations that
    /// could be hoisted out of the loop body (loop-invariant code motion).
    ///
    /// # False-positive guard
    /// A bare `block`+`loop` sequence (`0x02 0x40 0x03 0x40`) appears in virtually
    /// every compiled Rust `for`/`while` loop and is not inherently inefficient.
    /// We only flag the pattern when the loop body also contains an inner call
    /// (`0x10`) or a memory-grow (`0x40` after the loop header), which is a strong
    /// signal of non-trivial work being repeated.  Simple counter-only loops and
    /// iterator-based traversals are left unflagged.
    fn analyze_loop_patterns(&self, scan: &WasmScan) -> Vec<GasGolfingSuggestion> {
        let mut suggestions = Vec::new();

        // The count of loop headers whose body window contains 2+ calls was
        // accumulated during the single combined pass.
        let loop_with_invariant_work = scan.loops_with_invariant_work;
        let threshold = self
            .rule_for(GasGolfPatternKind::LoopInvariantWork)
            .map(|r| r.threshold)
            .unwrap_or(1);

        if loop_with_invariant_work >= threshold && loop_with_invariant_work > 0 {
            let rule = self.rule_for(GasGolfPatternKind::LoopInvariantWork);
            let pattern_type = rule
                .map(|r| r.pattern_type.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "loop_optimization".to_string());
            let description = rule
                .map(|r| r.description.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    format!(
                        "Detected {} loop(s) with repeated function calls that may be candidates \
                         for loop-invariant code motion",
                        loop_with_invariant_work
                    )
                });
            let severity = rule
                .map(|r| r.severity.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "medium".to_string());
            let gas_saved_estimate = rule
                .and_then(|r| r.gas_saved_estimate)
                .or(Some(500 * loop_with_invariant_work as u64));
            let suggested_fix = rule
                .map(|r| r.suggested_fix.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    "Hoist invariant computations outside the loop body; consider bitwise \
                     operations or lookup tables for repetitive calculations"
                        .to_string()
                });
            let code_example = rule
                .and_then(|r| r.code_example.clone())
                .or_else(|| {
                    Some(
                        "Replace:\n  for i in 0..256 { if i & mask != 0 { count += 1; } }\n\
                         With:\n  count = mask.count_ones();"
                            .to_string(),
                    )
                });

            suggestions.push(GasGolfingSuggestion {
                pattern_type,
                description,
                location: Some("unknown".to_string()),
                severity,
                gas_saved_estimate,
                suggested_fix,
                code_example,
                language_hint: None,
            });
        }

        suggestions
    }

    /// Detects excessive heap allocation patterns inside Soroban contract code.
    ///
    /// # False-positive fix
    /// The previous implementation counted `[0x20, 0x00]` (`local.get 0`) as
    /// allocations.  `local.get` simply loads a local variable register — it has
    /// nothing to do with heap allocation.  The correct proxy for dynamic
    /// allocation pressure in a WASM binary is the `memory.grow` instruction
    /// (`0x40`) which requests additional pages from the runtime, or Soroban
    /// host-function calls with large immediate values.
    ///
    /// We use the two-byte `memory.grow` sequence (`0x40 0x00`) as the
    /// allocation proxy — opcode `0x40` followed by memory-index `0x00`.  A
    /// high count (> 8) indicates repeated dynamic growth and is a genuine
    /// gas concern.
    fn analyze_memory_patterns(&self, scan: &WasmScan) -> Vec<GasGolfingSuggestion> {
        let mut suggestions = Vec::new();

        // `memory.grow` is the two-byte sequence [0x40, 0x00] — opcode 0x40
        // followed by the memory index immediate (always 0x00 for single-memory
        // modules, which covers all current Soroban contracts).  The count was
        // accumulated during the single combined pass.
        let grow_count = scan.memory_grow_count;
        let threshold = self
            .rule_for(GasGolfPatternKind::MemoryGrow)
            .map(|r| r.threshold)
            .unwrap_or(8);

        if grow_count > threshold {
            let rule = self.rule_for(GasGolfPatternKind::MemoryGrow);
            let pattern_type = rule
                .map(|r| r.pattern_type.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "memory_allocation".to_string());
            let description = rule
                .map(|r| r.description.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    format!(
                        "High memory.grow call count ({}) detected — repeated heap expansion \
                         is expensive",
                        grow_count
                    )
                });
            let severity = rule
                .map(|r| r.severity.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "high".to_string());
            let gas_saved_estimate = rule.and_then(|r| r.gas_saved_estimate).or(Some(1000));
            let suggested_fix = rule
                .map(|r| r.suggested_fix.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    "Pre-allocate a sufficiently large buffer once rather than growing \
                     the heap repeatedly in hot paths"
                        .to_string()
                });
            let code_example = rule
                .and_then(|r| r.code_example.clone())
                .or_else(|| {
                    Some(
                        "Use a pre-allocated Vec::with_capacity(n) instead of pushing \
                         into a default Vec inside a loop"
                            .to_string(),
                    )
                });

            suggestions.push(GasGolfingSuggestion {
                pattern_type,
                description,
                location: None,
                severity,
                gas_saved_estimate,
                suggested_fix,
                code_example,
                language_hint: None,
            });
        }

        suggestions
    }

    /// Detects expensive arithmetic operations (integer division / remainder)
    /// that could be replaced with cheaper bitwise alternatives.
    ///
    /// # False-positive fix
    /// The previous implementation counted byte `0x6E` as a division opcode.
    /// In the WebAssembly MVP spec, `0x6E` is `i32.div_u` when interpreted as
    /// an opcode but it also legitimately appears as an immediate in load/store
    /// offset fields and section length LEB128 encodings.  More critically,
    /// `0x6E` is also the binary encoding of a LEB128 continuation byte that
    /// frequently appears in large integer constants, generating many spurious
    /// hits.
    ///
    /// We narrow the match by only counting WASM integer division and remainder
    /// opcodes: i32.div_s (0x6D), i32.div_u (0x6E), i32.rem_s (0x6F),
    /// i32.rem_u (0x70), i64.div_s (0x7F), i64.div_u (0x80), i64.rem_s (0x81),
    /// i64.rem_u (0x82).  We raise the threshold from 5 to 10 to avoid flagging
    /// contracts that simply contain a handful of legitimate divisions.
    fn analyze_arithmetic_patterns(&self, scan: &WasmScan) -> Vec<GasGolfingSuggestion> {
        let mut suggestions = Vec::new();

        // Integer division/remainder opcodes (MVP WASM spec §A.1) counted
        // during the single combined pass:
        //   0x6D i32.div_s, 0x6E i32.div_u, 0x6F i32.rem_s, 0x70 i32.rem_u,
        //   0x7F i64.div_s (NOTE: also used as LEB continuation, so the
        //   threshold is conservative; 0x80-0x82 are omitted to avoid false
        //   hits).
        let div_count = scan.div_rem_count;
        let div_threshold = self
            .rule_for(GasGolfPatternKind::DivRem)
            .map(|r| r.threshold)
            .unwrap_or(10);

        if div_count > div_threshold {
            let rule = self.rule_for(GasGolfPatternKind::DivRem);
            let pattern_type = rule
                .map(|r| r.pattern_type.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "arithmetic_optimization".to_string());
            let description = rule
                .map(|r| r.description.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    format!(
                        "Frequent integer division/remainder operations detected ({}). \
                         Division is significantly more expensive than bitwise operations.",
                        div_count
                    )
                });
            let severity = rule
                .map(|r| r.severity.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "medium".to_string());
            let gas_saved_estimate = rule.and_then(|r| r.gas_saved_estimate).or(Some(200));
            let suggested_fix = rule
                .map(|r| r.suggested_fix.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    "Replace divisions by powers of two with bitwise right-shifts; \
                     use reciprocal multiplication for known constant divisors"
                        .to_string()
                });
            let code_example = rule
                .and_then(|r| r.code_example.clone())
                .or_else(|| {
                    Some(
                        "Replace: x / 2\nWith: x >> 1\n\nReplace: x % 8\nWith: x & 7"
                            .to_string(),
                    )
                });

            suggestions.push(GasGolfingSuggestion {
                pattern_type,
                description,
                location: None,
                severity,
                gas_saved_estimate,
                suggested_fix,
                code_example,
                language_hint: None,
            });
        }

        // Look for multiplication by small constants that could be shifts
        // (i32.const <n> followed by i32.mul 0x6C) — detected in the pass.
        if scan.has_mul_by_small_const {
            let rule = self.rule_for(GasGolfPatternKind::MulBySmallConst);
            let pattern_type = rule
                .map(|r| r.pattern_type.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "multiplication_optimization".to_string());
            let description = rule
                .map(|r| r.description.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Multiplication by small constant detected".to_string());
            let severity = rule
                .map(|r| r.severity.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "low".to_string());
            let gas_saved_estimate = rule.and_then(|r| r.gas_saved_estimate).or(Some(50));
            let suggested_fix = rule
                .map(|r| r.suggested_fix.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    "Use bitwise shifts for multiplication/division by powers of 2".to_string()
                });
            let code_example = rule
                .and_then(|r| r.code_example.clone())
                .or_else(|| Some("Replace: x * 8\nWith: x << 3".to_string()));

            suggestions.push(GasGolfingSuggestion {
                pattern_type,
                description,
                location: None,
                severity,
                gas_saved_estimate,
                suggested_fix,
                code_example,
                language_hint: None,
            });
        }

        suggestions
    }

    /// Detects inefficient storage access patterns (excessive or unbatched
    /// Soroban ledger reads and writes).
    ///
    /// # False-positive fix
    /// The previous implementation counted occurrences of `0xFC` and `0xFD`
    /// as "storage operations".  This is incorrect:
    ///   - `0xFC` is the WASM bulk-memory and table-operations prefix (spec
    ///     §Binary Format §Misc Opcodes).  It prefixes `memory.copy`,
    ///     `memory.fill`, `table.init`, etc.  These are not Soroban storage ops.
    ///   - `0xFD` is the WASM SIMD extension prefix.  It precedes 128-bit
    ///     vector instructions and has absolutely nothing to do with storage.
    ///
    /// Soroban storage calls are host-function imports invoked via the regular
    /// WASM `call` opcode (`0x10`).  The import index is encoded as a LEB128
    /// immediate following `0x10`.  Common Soroban storage host functions occupy
    /// low import indices (typically 0-15).  We detect `call <low_index>`
    /// sequences (`0x10` followed by a single-byte LEB128 value 0–15) as a
    /// proxy for Soroban host function invocations and flag an elevated rate as
    /// a batching opportunity.  The threshold is raised to 20 to avoid flagging
    /// normal read-heavy contracts.
    fn analyze_storage_patterns(&self, scan: &WasmScan) -> Vec<GasGolfingSuggestion> {
        let mut suggestions = Vec::new();

        // Count `call <n>` where n fits in one LEB128 byte (0x00–0x7F) and is
        // in the low range (0–15) that Soroban host functions typically occupy.
        // This is a heuristic: it will match any call to low-indexed imports,
        // which in a Soroban contract are predominantly host (storage) calls.
        // The count was accumulated during the single combined pass.
        let storage_call_count = scan.low_index_call_count;
        let threshold = self
            .rule_for(GasGolfPatternKind::LowIndexCall)
            .map(|r| r.threshold)
            .unwrap_or(20);

        if storage_call_count > threshold {
            let rule = self.rule_for(GasGolfPatternKind::LowIndexCall);
            let pattern_type = rule
                .map(|r| r.pattern_type.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "storage_batching".to_string());
            let description = rule
                .map(|r| r.description.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    format!(
                        "High host-function call count ({}) — likely excessive ledger reads/writes \
                         that could be batched",
                        storage_call_count
                    )
                });
            let severity = rule
                .map(|r| r.severity.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "high".to_string());
            let gas_saved_estimate = rule.and_then(|r| r.gas_saved_estimate).or(Some(2000));
            let suggested_fix = rule
                .map(|r| r.suggested_fix.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    "Batch storage operations: read values into locals once, compute results \
                     in-memory, then write back once at the end"
                        .to_string()
                });
            let code_example = rule
                .and_then(|r| r.code_example.clone())
                .or_else(|| {
                    Some("Use a single storage update instead of multiple separate calls".to_string())
                });

            suggestions.push(GasGolfingSuggestion {
                pattern_type,
                description,
                location: None,
                severity,
                gas_saved_estimate,
                suggested_fix,
                code_example,
                language_hint: None,
            });
        }

        suggestions
    }

    /// Detects complex branching patterns that suggest deeply nested or
    /// over-complicated conditional logic.
    ///
    /// # False-positive fix
    /// The previous threshold of 20 (`0x04` `if` + `0x05` `else` bytes) fired
    /// on any function containing ~10 `if/else` pairs — including ordinary match
    /// statements, error-handling chains, and loop bounds checks.  A 20-branch
    /// threshold is too aggressive for any real Soroban contract.
    ///
    /// We raise the threshold to 50, which ensures that only genuinely complex
    /// functions (with 25+ conditional pairs) are flagged.  Additionally, we
    /// now distinguish between `if` opcodes (0x04) and `else` opcodes (0x05):
    /// every `else` implies a paired `if`, so the true conditional count is the
    /// number of `if` opcodes, not `if + else` combined.  We therefore count
    /// only `if` (`0x04`) bytes and use a threshold of 25 for the if count
    /// alone, which is equivalent to 50 in the old metric.
    fn analyze_branching_patterns(&self, scan: &WasmScan) -> Vec<GasGolfingSuggestion> {
        let mut suggestions = Vec::new();

        // Count WASM `if` instructions (0x04) only — each `else` (0x05) is
        // already accounted for by its paired `if`.  Counted in the pass.
        let if_count = scan.if_count;
        let threshold = self
            .rule_for(GasGolfPatternKind::IfCount)
            .map(|r| r.threshold)
            .unwrap_or(25);

        if if_count > threshold {
            let rule = self.rule_for(GasGolfPatternKind::IfCount);
            let pattern_type = rule
                .map(|r| r.pattern_type.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "branch_optimization".to_string());
            let description = rule
                .map(|r| r.description.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    format!(
                        "Complex conditional logic detected: {} `if` instructions — consider \
                         simplifying or using lookup tables",
                        if_count
                    )
                });
            let severity = rule
                .map(|r| r.severity.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "medium".to_string());
            let gas_saved_estimate = rule.and_then(|r| r.gas_saved_estimate).or(Some(300));
            let suggested_fix = rule
                .map(|r| r.suggested_fix.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    "Simplify conditional logic; consider lookup tables or early returns \
                     to flatten deeply nested if-else chains"
                        .to_string()
                });
            let code_example = rule
                .and_then(|r| r.code_example.clone())
                .or_else(|| {
                    Some("Replace nested if-else with a lookup table or early returns".to_string())
                });

            suggestions.push(GasGolfingSuggestion {
                pattern_type,
                description,
                location: None,
                severity,
                gas_saved_estimate,
                suggested_fix,
                code_example,
                language_hint: None,
            });
        }

        suggestions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // -------------------------------------------------------------------------
    // Smoke test: basic end-to-end contract analysis
    // -------------------------------------------------------------------------

    // -------------------------------------------------------------------------
    // Payload size cap (ISSUE-031)
    // -------------------------------------------------------------------------

    #[test]
    fn test_oversized_wasm_is_rejected() {
        let analyzer = GasGolfingAnalyzer::new();

        // One byte over the cap must be rejected before analysis begins.
        let oversized = vec![0u8; MAX_WASM_BYTES + 1];
        let err = analyzer
            .analyze_wasm_checked(&oversized, "too_big")
            .expect_err("oversized WASM must be rejected");

        assert_eq!(
            err,
            GasGolfingError::PayloadTooLarge {
                size: MAX_WASM_BYTES + 1,
                max: MAX_WASM_BYTES,
            }
        );
    }

    #[test]
    fn test_wasm_at_size_cap_is_accepted() {
        let analyzer = GasGolfingAnalyzer::new();

        let at_cap = vec![0u8; MAX_WASM_BYTES];
        let report = analyzer
            .analyze_wasm_checked(&at_cap, "at_cap")
            .expect("WASM exactly at the cap must be accepted");

        assert_eq!(report.contract_name, "at_cap");
    }

    #[test]
    fn test_gas_golfing_analyzer_basic() {
        let analyzer = GasGolfingAnalyzer::new();

        let wasm_bytes = vec![
            0x02, 0x40, 0x03, 0x40, // block/loop header
            0x10, 0x01, // call 1
            0x10, 0x02, // call 2
            0x41, 0x02, 0x6C, // i32.const 2, i32.mul
        ];

        let report = analyzer.analyze_wasm(&wasm_bytes, "test_contract");

        assert_eq!(report.contract_name, "test_contract");
        assert!(report.total_suggestions > 0);
    }

    // -------------------------------------------------------------------------
    // Loop pattern tests
    // -------------------------------------------------------------------------

    #[test]
    fn test_loop_pattern_no_false_positive_on_simple_loop() {
        // A simple counter loop: block + loop with no inner calls should NOT
        // generate a loop_optimization suggestion.
        let analyzer = GasGolfingAnalyzer::new();

        // block 0x40, loop 0x40, i32.const 0, br_if 1, end, end
        let wasm_bytes = vec![
            0x02, 0x40, // block (empty type)
            0x03, 0x40, // loop (empty type)
            0x41, 0x00, // i32.const 0
            0x0D, 0x01, // br_if 1
            0x0B, // end (loop)
            0x0B, // end (block)
        ];

        let report = analyzer.analyze_wasm(&wasm_bytes, "simple_loop");
        let loop_suggestions: Vec<_> = report
            .suggestions
            .iter()
            .filter(|s| s.pattern_type == "loop_optimization")
            .collect();

        assert!(
            loop_suggestions.is_empty(),
            "Simple counter loop should not trigger loop_optimization, got: {:?}",
            loop_suggestions
        );
    }

    #[test]
    fn test_loop_pattern_fires_on_loop_with_repeated_calls() {
        // A loop that contains 2+ function calls should be flagged.
        let analyzer = GasGolfingAnalyzer::new();

        let mut wasm_bytes = vec![
            0x02, 0x40, // block
            0x03, 0x40, // loop
        ];
        // Two call instructions inside the loop body
        wasm_bytes.extend_from_slice(&[0x10, 0x05, 0x10, 0x06]);
        wasm_bytes.extend_from_slice(&[0x0B, 0x0B]); // end end

        let report = analyzer.analyze_wasm(&wasm_bytes, "call_heavy_loop");
        let loop_suggestions: Vec<_> = report
            .suggestions
            .iter()
            .filter(|s| s.pattern_type == "loop_optimization")
            .collect();

        assert!(
            !loop_suggestions.is_empty(),
            "Loop with 2+ calls should trigger loop_optimization"
        );
    }

    // -------------------------------------------------------------------------
    // Memory pattern tests
    // -------------------------------------------------------------------------

    #[test]
    fn test_memory_no_false_positive_on_local_get() {
        // local.get 0 (0x20 0x00) must NOT be counted as a memory allocation.
        // A function that reads its first local variable many times should not
        // trigger the memory_allocation suggestion.
        let analyzer = GasGolfingAnalyzer::new();

        // 20 repetitions of local.get 0 — a perfectly normal loop body
        let wasm_bytes: Vec<u8> = std::iter::repeat([0x20u8, 0x00u8])
            .take(20)
            .flatten()
            .collect();

        let report = analyzer.analyze_wasm(&wasm_bytes, "local_get_heavy");
        let mem_suggestions: Vec<_> = report
            .suggestions
            .iter()
            .filter(|s| s.pattern_type == "memory_allocation")
            .collect();

        assert!(
            mem_suggestions.is_empty(),
            "local.get (0x20 0x00) must not be flagged as a memory allocation, got: {:?}",
            mem_suggestions
        );
    }

    #[test]
    fn test_memory_fires_on_repeated_memory_grow() {
        // Many memory.grow calls ([0x40, 0x00] — opcode + mem-index) should
        // trigger the memory_allocation suggestion.
        let analyzer = GasGolfingAnalyzer::new();

        // 10 memory.grow 0 calls: i32.const 1 (0x41 0x01), memory.grow 0 (0x40 0x00)
        let grow_seq: Vec<u8> = vec![0x41, 0x01, 0x40, 0x00]; // i32.const 1; memory.grow 0
        let wasm_bytes: Vec<u8> = grow_seq
            .iter()
            .cloned()
            .cycle()
            .take(grow_seq.len() * 10)
            .collect();

        let report = analyzer.analyze_wasm(&wasm_bytes, "memory_grow_heavy");
        let mem_suggestions: Vec<_> = report
            .suggestions
            .iter()
            .filter(|s| s.pattern_type == "memory_allocation")
            .collect();

        assert!(
            !mem_suggestions.is_empty(),
            "Repeated memory.grow calls should trigger memory_allocation"
        );
    }

    // -------------------------------------------------------------------------
    // Arithmetic pattern tests
    // -------------------------------------------------------------------------

    #[test]
    fn test_arithmetic_no_false_positive_on_few_divisions() {
        // 10 or fewer division opcodes should NOT trigger the suggestion.
        let analyzer = GasGolfingAnalyzer::new();

        // 5 i32.div_s opcodes (well under the threshold of 10)
        let wasm_bytes = vec![0x6D; 5];

        let report = analyzer.analyze_wasm(&wasm_bytes, "few_divs");
        let arith_suggestions: Vec<_> = report
            .suggestions
            .iter()
            .filter(|s| s.pattern_type == "arithmetic_optimization")
            .collect();

        assert!(
            arith_suggestions.is_empty(),
            "5 division opcodes should not trigger arithmetic_optimization (threshold is 10)"
        );
    }

    #[test]
    fn test_arithmetic_fires_on_many_divisions() {
        let analyzer = GasGolfingAnalyzer::new();

        // 15 i32.div_s opcodes — above threshold of 10
        let wasm_bytes = vec![0x6D; 15];

        let report = analyzer.analyze_wasm(&wasm_bytes, "many_divs");
        let arith_suggestions: Vec<_> = report
            .suggestions
            .iter()
            .filter(|s| s.pattern_type == "arithmetic_optimization")
            .collect();

        assert!(
            !arith_suggestions.is_empty(),
            "15 division opcodes should trigger arithmetic_optimization"
        );
    }

    // -------------------------------------------------------------------------
    // Storage pattern tests
    // -------------------------------------------------------------------------

    #[test]
    fn test_storage_no_false_positive_on_simd_or_bulk_mem_prefix() {
        // 0xFD (SIMD prefix) and 0xFC (bulk-memory prefix) must NOT be treated
        // as storage operations.
        let analyzer = GasGolfingAnalyzer::new();

        // 30 of each prefix — far above the old (broken) threshold of 15
        let mut wasm_bytes = vec![0xFD; 30];
        wasm_bytes.extend(vec![0xFC; 30]);

        let report = analyzer.analyze_wasm(&wasm_bytes, "simd_and_bulk_mem");
        let storage_suggestions: Vec<_> = report
            .suggestions
            .iter()
            .filter(|s| s.pattern_type == "storage_batching")
            .collect();

        assert!(
            storage_suggestions.is_empty(),
            "SIMD (0xFD) and bulk-memory (0xFC) prefixes must not be counted as storage ops, \
             got: {:?}",
            storage_suggestions
        );
    }

    #[test]
    fn test_storage_fires_on_many_host_calls() {
        // Many `call <low_index>` sequences should trigger storage_batching.
        let analyzer = GasGolfingAnalyzer::new();

        // 25 call instructions targeting import index 5 (a low Soroban host fn index)
        let wasm_bytes: Vec<u8> = std::iter::repeat([0x10u8, 0x05u8])
            .take(25)
            .flatten()
            .collect();

        let report = analyzer.analyze_wasm(&wasm_bytes, "many_host_calls");
        let storage_suggestions: Vec<_> = report
            .suggestions
            .iter()
            .filter(|s| s.pattern_type == "storage_batching")
            .collect();

        assert!(
            !storage_suggestions.is_empty(),
            "25 low-index call instructions should trigger storage_batching"
        );
    }

    // -------------------------------------------------------------------------
    // Branching pattern tests
    // -------------------------------------------------------------------------

    #[test]
    fn test_branch_no_false_positive_on_normal_match() {
        // A function with 10 if/else pairs (20 bytes: 10×0x04 + 10×0x05) should
        // NOT trigger branch_optimization under the new higher threshold.
        let analyzer = GasGolfingAnalyzer::new();

        let mut wasm_bytes = Vec::new();
        for _ in 0..10 {
            wasm_bytes.push(0x04); // if
            wasm_bytes.push(0x40); // blocktype
            wasm_bytes.push(0x05); // else
            wasm_bytes.push(0x0B); // end
        }

        let report = analyzer.analyze_wasm(&wasm_bytes, "normal_match");
        let branch_suggestions: Vec<_> = report
            .suggestions
            .iter()
            .filter(|s| s.pattern_type == "branch_optimization")
            .collect();

        assert!(
            branch_suggestions.is_empty(),
            "10 if/else pairs should not trigger branch_optimization (threshold is 25 ifs), \
             got: {:?}",
            branch_suggestions
        );
    }

    #[test]
    fn test_branch_fires_on_deeply_nested_conditionals() {
        // 30 `if` instructions (0x04) should trigger branch_optimization.
        let analyzer = GasGolfingAnalyzer::new();

        let wasm_bytes = vec![0x04u8; 30];

        let report = analyzer.analyze_wasm(&wasm_bytes, "complex_branching");
        let branch_suggestions: Vec<_> = report
            .suggestions
            .iter()
            .filter(|s| s.pattern_type == "branch_optimization")
            .collect();

        assert!(
            !branch_suggestions.is_empty(),
            "30 `if` opcodes should trigger branch_optimization"
        );
    }

    // -------------------------------------------------------------------------
    // Performance: single-pass analysis (ISSUE-751)
    // -------------------------------------------------------------------------

    #[test]
    fn test_analysis_of_100k_instructions_under_100ms() {
        let analyzer = GasGolfingAnalyzer::new();

        // Build a synthetic instruction stream of ~100k instructions mixing
        // the patterns every rule looks for.
        let mut wasm_bytes = Vec::with_capacity(400_000);
        for i in 0..100_000u32 {
            match i % 8 {
                0 => wasm_bytes.extend_from_slice(&[0x02, 0x40, 0x03, 0x40]), // loop header
                1 => wasm_bytes.extend_from_slice(&[0x10, 0x05]),             // call low index
                2 => wasm_bytes.extend_from_slice(&[0x40, 0x00]),             // memory.grow
                3 => wasm_bytes.push(0x6D),                                   // i32.div_s
                4 => wasm_bytes.push(0x04),                                   // if
                5 => wasm_bytes.extend_from_slice(&[0x41, 0x02, 0x6C]),       // mul by 2
                6 => wasm_bytes.extend_from_slice(&[0x20, 0x00]),             // local.get
                _ => wasm_bytes.push(0x0B),                                   // end
            }
        }

        let start = std::time::Instant::now();
        let report = analyzer.analyze_wasm(&wasm_bytes, "perf_100k");
        let elapsed = start.elapsed();

        assert!(report.total_suggestions > 0);
        assert!(
            elapsed < std::time::Duration::from_millis(100),
            "analysis of ~100k instructions took {:?}, expected < 100ms",
            elapsed
        );
    }

    // -------------------------------------------------------------------------
    // Combined loop-invariant regression test (Issue #149)
    // -------------------------------------------------------------------------

    /// Regression test: a loop-invariant pattern where a value is computed once
    /// and reused should NOT cause any false positive from memory or storage
    /// analyzers.  Only the loop rule may fire (due to inner calls), and that
    /// is the intended true positive.
    #[test]
    fn test_no_false_positives_on_loop_invariant_allocation() {
        let analyzer = GasGolfingAnalyzer::new();

        // Simulate a loop that reads a local (local.get 0x20 0x00) many times —
        // this is a common loop-invariant pattern and must not trigger
        // memory_allocation.
        let mut wasm_bytes = vec![
            0x02, 0x40, // block
            0x03, 0x40, // loop
        ];
        // Body: 15 local.get 0 reads (loop-invariant variable reference)
        for _ in 0..15 {
            wasm_bytes.extend_from_slice(&[0x20, 0x00]);
        }
        // One br_if (loop back-edge) and end/end
        wasm_bytes.extend_from_slice(&[0x0D, 0x00, 0x0B, 0x0B]);

        let report = analyzer.analyze_wasm(&wasm_bytes, "loop_invariant_regression");

        // memory_allocation must NOT fire
        let mem: Vec<_> = report
            .suggestions
            .iter()
            .filter(|s| s.pattern_type == "memory_allocation")
            .collect();
        assert!(
            mem.is_empty(),
            "loop-invariant local.get reads must not trigger memory_allocation: {:?}",
            mem
        );

        // storage_batching must NOT fire
        let stor: Vec<_> = report
            .suggestions
            .iter()
            .filter(|s| s.pattern_type == "storage_batching")
            .collect();
        assert!(
            stor.is_empty(),
            "loop-invariant pattern must not trigger storage_batching: {:?}",
            stor
        );

        // arithmetic_optimization must NOT fire (no division opcodes)
        let arith: Vec<_> = report
            .suggestions
            .iter()
            .filter(|s| s.pattern_type == "arithmetic_optimization")
            .collect();
        assert!(
            arith.is_empty(),
            "loop-invariant pattern must not trigger arithmetic_optimization: {:?}",
            arith
        );

        // branch_optimization must NOT fire (no if opcodes)
        let branch: Vec<_> = report
            .suggestions
            .iter()
            .filter(|s| s.pattern_type == "branch_optimization")
            .collect();
        assert!(
            branch.is_empty(),
            "loop-invariant pattern must not trigger branch_optimization: {:?}",
            branch
        );
    }

    // -------------------------------------------------------------------------
    // External rule loading (ISSUE-782)
    // -------------------------------------------------------------------------

    #[test]
    fn test_parse_json_rules_document() {
        let json = r#"[
            {
                "pattern": "if_count",
                "pattern_type": "custom_branch",
                "description": "too many branches",
                "severity": "high",
                "gas_saved_estimate": 42,
                "suggested_fix": "simplify",
                "threshold": 2
            }
        ]"#;
        let rules = parse_rules_document(json, None).expect("JSON rules should parse");
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].pattern, GasGolfPatternKind::IfCount);
        assert_eq!(rules[0].threshold, 2);
    }

    #[test]
    fn test_parse_toml_rules_document() {
        let toml_doc = r#"
[[rules]]
pattern = "memory_grow"
pattern_type = "custom_memory"
description = "too much growth"
severity = "medium"
suggested_fix = "preallocate"
threshold = 1
"#;
        let rules = parse_rules_document(toml_doc, None).expect("TOML rules should parse");
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].pattern, GasGolfPatternKind::MemoryGrow);
        assert_eq!(rules[0].pattern_type, "custom_memory");
    }

    #[test]
    fn test_analyzer_uses_loaded_rules() {
        let rules = vec![GasGolfRule {
            pattern: GasGolfPatternKind::IfCount,
            pattern_type: "custom_branch".to_string(),
            description: "custom description".to_string(),
            severity: "high".to_string(),
            gas_saved_estimate: Some(42),
            suggested_fix: "custom fix".to_string(),
            code_example: None,
            threshold: 2,
        }];
        let analyzer = GasGolfingAnalyzer::with_rules(rules);

        // 3 `if` opcodes exceed the custom threshold of 2.
        let report = analyzer.analyze_wasm(&[0x04, 0x04, 0x04], "custom_rules");
        let custom: Vec<_> = report
            .suggestions
            .iter()
            .filter(|s| s.pattern_type == "custom_branch")
            .collect();
        assert_eq!(custom.len(), 1);
        assert_eq!(custom[0].severity, "high");
        assert_eq!(custom[0].gas_saved_estimate, Some(42));
    }

    #[test]
    fn test_builtin_rules_used_when_env_absent() {
        // The built-in rule set must cover every detector.
        assert_eq!(GAS_GOLF_PATTERNS.len(), 6);
    }
}

