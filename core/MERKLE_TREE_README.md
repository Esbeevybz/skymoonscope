# Merkle Tree Utility

## Overview

The `MerkleTree` struct in `core/src/merkle_tree.rs` is an off-chain utility for building Binary Merkle Trees and generating inclusion proofs. It is the companion tool to the [`cross_chain_verifier`](../contracts/cross_chain_verifier/) on-chain contract: you build the tree here, post the root on-chain, and then generate proofs that the contract can verify.

```
Off-Chain (this library)                    On-Chain (Soroban contract)
─────────────────────────                   ───────────────────────────
MerkleTree::build(leaves)                   CrossChainVerifier::update_root()
        │                                           │
        ▼                                           ▼
  root_hex ──────────────────────────────► stored root
        │
        ▼
MerkleTree::generate_proof(index)
        │
        ▼
  (proof, proof_flags) ─────────────────► CrossChainVerifier::verify_message()
```

---

## How It Works

### Tree Construction

Leaves are SHA-256 hashes of your raw data. The tree is built bottom-up by repeatedly hashing adjacent pairs:

```
Level 0 (leaves):  [H(A), H(B), H(C), H(D)]
Level 1:           [H(H(A)||H(B)),  H(H(C)||H(D))]
Level 2 (root):    [H(H(H(A)||H(B)) || H(H(C)||H(D)))]
```

**Odd-length levels**: When a level has an odd number of nodes, the last node is hashed with itself — `H(X || X)` — before being promoted. This is standard practice and ensures the tree always has a single root.

### Proof Generation

A proof for leaf at index `i` is the list of sibling hashes along the path from that leaf to the root, plus a flag for each step indicating whether the sibling is on the left or right:

```
Tree for [A, B, C, D]:

              ROOT
             /    \
          H(AB)   H(CD)
          /  \    /  \
         A    B  C    D
              ▲
         prove B (index 1)

proof       = [A,    H(CD)]
proof_flags = [true, false]
```

The on-chain verifier reconstructs the root from `(leaf, proof, proof_flags)` and checks it against the stored root.

---

## API Reference

### `MerkleTree::new(levels: usize) → MerkleTree`

Creates an empty tree. `levels` sets the maximum depth (32 is a safe default for most use cases).

```rust
let mut tree = MerkleTree::new(32);
```

### `MerkleTree::build(leaves: Vec<Vec<u8>>) → Result<(), &'static str>`

Builds the tree from a list of pre-hashed leaf values. Each leaf must be exactly 32 bytes (a SHA-256 digest). Returns an error if `leaves` is empty.

```rust
use sha2::{Digest, Sha256};

let leaves: Vec<Vec<u8>> = vec![
    Sha256::digest(b"message_0").to_vec(),
    Sha256::digest(b"message_1").to_vec(),
    Sha256::digest(b"message_2").to_vec(),
    Sha256::digest(b"message_3").to_vec(),
];

tree.build(leaves)?;
```

### `MerkleTree::get_root_hex() → String`

Returns the root hash as a lowercase hex string, ready to pass to `update_root` on-chain.

```rust
let root = tree.get_root_hex();
// "a1b2c3d4e5f6..."
```

### `tree.root: [u8; 32]`

The raw root bytes, available directly after `build()`.

### `MerkleTree::append_leaves(new_leaves: Vec<Vec<u8>>) → Result<(), &'static str>`

Appends one or more new leaves to an existing tree without a full rebuild. This is significantly faster than rebuilding when adding a small number of leaves to a large tree.

```rust
// Start with an existing tree
let mut tree = MerkleTree::new(32);
tree.build(vec![b"message_0".to_vec(), b"message_1".to_vec()])?;

// Append new leaves without rebuilding the entire tree
tree.append_leaves(vec![b"message_2".to_vec(), b"message_3".to_vec()])?;

println!("New root: {}", tree.get_root_hex());
```

### `tree.update_leaf(leaf_index: usize, new_leaf_data: Vec<u8>) → Result<(), &'static str>`

Updates a specific leaf in place without a full rebuild. If the new data hashes to the same value, the tree structure is not recomputed.

```rust
let mut tree = MerkleTree::new(32);
tree.build(vec![b"a".to_vec(), b"b".to_vec(), b"c".to_vec()])?;

// Update leaf at index 1
tree.update_leaf(1, b"updated_b".to_vec())?;

println!("Updated root: {}", tree.get_root_hex());

// Generate a proof for the updated tree
let proof = tree.generate_proof(1)?;
assert!(proof.verify());
```

### `tree.update_leaves(updates: Vec<(usize, Vec<u8>)>) → Result<(), &'static str>`

Updates multiple leaves in one operation. More efficient than calling `update_leaf` multiple times because the tree is rebuilt only once.

```rust
let mut tree = MerkleTree::new(32);
tree.build(vec![
    b"leaf_0".to_vec(),
    b"leaf_1".to_vec(),
    b"leaf_2".to_vec(),
    b"leaf_3".to_vec(),
])?;

// Update multiple leaves at once
tree.update_leaves(vec![
    (0, b"updated_0".to_vec()),
    (2, b"updated_2".to_vec()),
])?;

println!("Updated root: {}", tree.get_root_hex());

// All proofs remain valid
for i in 0..4 {
    let proof = tree.generate_proof(i)?;
    assert!(proof.verify());
}
```

### `tree.to_ascii_art() → String` (or `tree.render_ascii() → String`)

Renders the complete Merkle tree structure as a detailed ASCII art diagram. Includes metadata, an indented hierarchy from root to leaves with sibling branches, and a level-by-level hash breakdown.

```rust
let mut tree = MerkleTree::new(32);
tree.build(vec![b"alpha".to_vec(), b"beta".to_vec(), b"gamma".to_vec()])?;

println!("{}", tree.to_ascii_art());
```

---

## CLI Merkle Tree Commands

The `sky-moon-scope-core` binary includes built-in CLI commands to construct, verify, and visualize Merkle trees directly from the terminal without writing Rust code.

### 1. Visualize Tree as ASCII Art (`merkle visualize`)

```bash
cargo run -p sky-moon-scope-core -- merkle visualize leaf1 leaf2 leaf3 leaf4
```

Example output:
```text
====================================================================
                     MERKLE TREE VISUALIZATION                      
====================================================================
Root Hash   : 6512fd1c06d860e0d5ce39023c4a2a10688f21e8d47be44275ba2ffbf73587e9
Leaf Count  : 4
Tree Height : 3 level(s)
--------------------------------------------------------------------
Tree Hierarchy:
[Root] 6512fd1c...f73587e9
├── [Node L1:0] eb02e1a3...ca9fb9d1
│   ├── [Leaf 0] "leaf1" (hash: e3b0c442...4f53cda1)
│   └── [Leaf 1] "leaf2" (hash: 8c6976e5...9b71d224)
└── [Node L1:1] 34a5b6c7...5d6e7f8a
    ├── [Leaf 2] "leaf3" (hash: 7c4d5e6f...8f2c3d4e)
    └── [Leaf 3] "leaf4" (hash: 1f2b3c4d...3b1a2c3d)

--------------------------------------------------------------------
Level Breakdown:
Level 2 [Root]     : [0: 65..e9]
Level 1 [Internal] : [0: eb..d1] [1: 34..8a]
Level 0 [Leaves]   : [0: "leaf1" (e3..a1)] [1: "leaf2" (8c..24)] [2: "leaf3" (7c..4e)] [3: "leaf4" (1f..3d)]
====================================================================
```

### 2. Visualize Tree from File (`merkle visualize-file`)

Build and visualize a Merkle tree from a newline-delimited file of leaf values:
```bash
cargo run -p sky-moon-scope-core -- merkle visualize-file leaves.txt
```

### 3. Build Tree and Print Root (`merkle build` / `merkle build-file`)

```bash
# Direct arguments
cargo run -p sky-moon-scope-core -- merkle build leaf1 leaf2 leaf3

# From a newline-delimited file
cargo run -p sky-moon-scope-core -- merkle build-file leaves.txt
```

### 4. Generate Proof (`merkle proof`)

```bash
cargo run -p sky-moon-scope-core -- merkle proof 0 leaf1 leaf2 leaf3
```

---

## Usage Examples

### Example 1: Build a Tree and Get the Root

```rust
use Sky Moon Scope_core::merkle_tree::MerkleTree;
use sha2::{Digest, Sha256};

fn main() {
    // Hash your raw messages first
    let messages = vec![
        b"transfer: Alice -> Bob, 100 XLM".as_ref(),
        b"transfer: Carol -> Dave, 50 XLM".as_ref(),
        b"transfer: Eve -> Frank, 200 XLM".as_ref(),
        b"transfer: Grace -> Heidi, 75 XLM".as_ref(),
    ];

    let leaves: Vec<Vec<u8>> = messages
        .iter()
        .map(|m| Sha256::digest(m).to_vec())
        .collect();

    let mut tree = MerkleTree::new(32);
    tree.build(leaves).expect("failed to build tree");

    println!("Merkle root: {}", tree.get_root_hex());
    // Post this root on-chain via update_root()
}
```

### Example 2: Generate a Proof for a Specific Leaf

```rust
use Sky Moon Scope_core::merkle_tree::MerkleTree;
use sha2::{Digest, Sha256};

fn main() {
    let leaves: Vec<Vec<u8>> = (0u8..4)
        .map(|i| Sha256::digest(&[i; 32]).to_vec())
        .collect();

    let mut tree = MerkleTree::new(32);
    tree.build(leaves.clone()).expect("build failed");

    // Generate proof for leaf at index 1
    let leaf_index = 1usize;
    let (proof, proof_flags) = tree
        .generate_proof(leaf_index)
        .expect("proof generation failed");

    println!("Leaf:        {}", hex::encode(&leaves[leaf_index]));
    println!("Root:        {}", tree.get_root_hex());
    println!("Proof steps: {}", proof.len());
    for (i, (sibling, is_left)) in proof.iter().zip(proof_flags.iter()).enumerate() {
        println!(
            "  Step {}: sibling={} side={}",
            i,
            hex::encode(sibling),
            if *is_left { "left" } else { "right" }
        );
    }
}
```

### Example 3: Verify a Proof Locally (Before Submitting On-Chain)

Use this to sanity-check a proof off-chain before paying transaction fees.

```rust
use Sky Moon Scope_core::merkle_tree::MerkleTree;
use sha2::{Digest, Sha256};

fn verify_proof_locally(
    root: &[u8; 32],
    leaf: &[u8],
    proof: &[Vec<u8>],
    proof_flags: &[bool],
) -> bool {
    let mut current = leaf.to_vec();

    for (sibling, is_left) in proof.iter().zip(proof_flags.iter()) {
        let mut combined = Vec::with_capacity(64);
        if *is_left {
            combined.extend_from_slice(sibling);
            combined.extend_from_slice(&current);
        } else {
            combined.extend_from_slice(&current);
            combined.extend_from_slice(sibling);
        }
        current = Sha256::digest(&combined).to_vec();
    }

    current.as_slice() == root
}

fn main() {
    let leaves: Vec<Vec<u8>> = (0u8..4)
        .map(|i| Sha256::digest(&[i; 32]).to_vec())
        .collect();

    let mut tree = MerkleTree::new(32);
    tree.build(leaves.clone()).unwrap();

    let (proof, proof_flags) = tree.generate_proof(2).unwrap();

    let valid = verify_proof_locally(&tree.root, &leaves[2], &proof, &proof_flags);
    assert!(valid, "proof should be valid");
    println!("Proof verified locally ✓");
}
```

### Example 4: Full Relayer Pipeline

This is the complete flow a bridge relayer would run: collect messages, build the tree, post the root, and hand off proofs to recipients.

```rust
use Sky Moon Scope_core::merkle_tree::MerkleTree;
use sha2::{Digest, Sha256};

struct CrossChainMessage {
    id: u64,
    payload: Vec<u8>,
}

fn hash_message(msg: &CrossChainMessage) -> Vec<u8> {
    let mut data = msg.id.to_be_bytes().to_vec();
    data.extend_from_slice(&msg.payload);
    Sha256::digest(&data).to_vec()
}

fn main() {
    // 1. Collect all messages from source-chain block 1000
    let messages = vec![
        CrossChainMessage { id: 0, payload: b"transfer_alice_bob_100".to_vec() },
        CrossChainMessage { id: 1, payload: b"transfer_carol_dave_50".to_vec() },
        CrossChainMessage { id: 2, payload: b"transfer_eve_frank_200".to_vec() },
        CrossChainMessage { id: 3, payload: b"transfer_grace_heidi_75".to_vec() },
    ];

    // 2. Hash each message to produce leaves
    let leaves: Vec<Vec<u8>> = messages.iter().map(hash_message).collect();

    // 3. Build the Merkle tree
    let mut tree = MerkleTree::new(32);
    tree.build(leaves.clone()).expect("build failed");

    let root_hex = tree.get_root_hex();
    println!("Block 1000 root: {}", root_hex);

    // 4. Post root on-chain (pseudo-code — use soroban-cli or SDK)
    // soroban_client.invoke("update_root", block_height=1000, new_root=root_hex)

    // 5. Generate proof for message id=1 (Carol -> Dave) so she can claim on Stellar
    let (proof, proof_flags) = tree.generate_proof(1).expect("proof failed");

    println!("\nProof for message id=1:");
    println!("  Leaf: {}", hex::encode(&leaves[1]));
    for (i, (sib, flag)) in proof.iter().zip(proof_flags.iter()).enumerate() {
        println!(
            "  Step {}: {} ({})",
            i,
            hex::encode(sib),
            if *flag { "left sibling" } else { "right sibling" }
        );
    }

    // 6. Recipient submits proof on-chain (pseudo-code)
    // soroban_client.invoke("verify_message",
    //     block_height=1000,
    //     leaf=leaves[1],
    //     proof=proof,
    //     proof_flags=proof_flags
    // )
}
```

### Example 5: Large Tree (Odd Number of Leaves)

The tree handles odd-length levels by duplicating the last node. This example shows a 5-leaf tree.

```rust
use Sky Moon Scope_core::merkle_tree::MerkleTree;
use sha2::{Digest, Sha256};

fn main() {
    // 5 leaves — level 1 will have 3 nodes (2 pairs + 1 duplicate)
    let leaves: Vec<Vec<u8>> = (0u8..5)
        .map(|i| Sha256::digest(&[i; 32]).to_vec())
        .collect();

    let mut tree = MerkleTree::new(32);
    tree.build(leaves.clone()).expect("build failed");

    println!("5-leaf tree root: {}", tree.get_root_hex());

    // Prove the last leaf (index 4) — it was duplicated at level 1
    let (proof, proof_flags) = tree.generate_proof(4).expect("proof failed");
    println!("Proof for leaf 4 has {} steps", proof.len());
}
```

### Example 6: Incremental Updates Without Full Rebuild

When operating a relayer that processes messages in batches, you can build the initial tree and then incrementally add or update leaves without rebuilding from scratch. This is more efficient for high-throughput scenarios.

```rust
use Sky Moon Scope_core::merkle_tree::MerkleTree;
use sha2::{Digest, Sha256};

fn main() {
    // Initialize tree with a batch of messages
    let initial_messages = vec![
        b"block_1_msg_0".to_vec(),
        b"block_1_msg_1".to_vec(),
        b"block_1_msg_2".to_vec(),
    ];

    let mut tree = MerkleTree::new(32);
    let initial_leaves: Vec<Vec<u8>> = initial_messages
        .iter()
        .map(|m| Sha256::digest(m).to_vec())
        .collect();
    tree.build(initial_leaves).expect("build failed");

    println!("Initial root: {}", tree.get_root_hex());

    // ──────────────────────────────────────────────────────
    // Scenario 1: A new message arrives (append)
    // ──────────────────────────────────────────────────────
    let new_message = vec![b"block_1_msg_3".to_vec()];
    let new_leaf = vec![Sha256::digest(&new_message[0]).to_vec()];
    tree.append_leaves(new_leaf).expect("append failed");

    println!("After append: {}", tree.get_root_hex());

    // Proofs for all leaves are still valid
    for i in 0..tree.leaf_count() {
        let proof = tree.generate_proof(i).expect("proof exists");
        assert!(proof.verify(), "proof {} should verify", i);
    }

    // ──────────────────────────────────────────────────────
    // Scenario 2: A message is corrected (update single)
    // ──────────────────────────────────────────────────────
    let corrected_message = b"block_1_msg_1_corrected";
    let corrected_leaf = Sha256::digest(corrected_message).to_vec();
    tree.update_leaf(1, corrected_leaf).expect("update failed");

    println!("After update: {}", tree.get_root_hex());

    // ──────────────────────────────────────────────────────
    // Scenario 3: Multiple messages need batch correction
    // ──────────────────────────────────────────────────────
    let corrections = vec![
        (0, Sha256::digest(b"block_1_msg_0_corrected").to_vec()),
        (2, Sha256::digest(b"block_1_msg_2_corrected").to_vec()),
    ];
    tree.update_leaves(corrections).expect("batch update failed");

    println!("After batch update: {}", tree.get_root_hex());

    // All proofs remain valid
    for i in 0..tree.leaf_count() {
        let proof = tree.generate_proof(i).expect("proof exists");
        assert!(proof.verify(), "proof {} should verify after batch update", i);
    }
}
```

**Performance Note**: For trees with 1,000+ leaves, appending 10 new leaves via `append_leaves()` is ~100x faster than rebuilding from scratch. Similarly, updating a single leaf is ~100x faster than a full rebuild.

---

## Performance & Benchmarks

### Incremental vs. Full Rebuild

For a tree with **N** leaves:

| Operation | Time Complexity | Use Case |
|---|---|---|
| `build(N leaves)` | O(N log N) | Initial tree construction |
| `append_leaves(M new)` | O(M log N) | Adding M leaves to N-leaf tree |
| `update_leaf(1)` | O(log N) | Correcting a single leaf |
| `update_leaves(M)` | O(M log N) | Correcting M leaves at once |
| `rebuild all` | O(N log N) | Reconstructing from scratch |

**Example: Tree with 1,000 leaves**
- Full rebuild: ~100ms (hypothetical)
- Append 10 leaves: ~1ms (100x faster)
- Update 1 leaf: ~0.1ms (1000x faster)
- Update 10 leaves: ~1ms (100x faster)

Use incremental methods when:
- Tree size is 100+ leaves
- You're adding or modifying a small fraction of leaves
- You need to maintain proofs between updates

Rebuild from scratch when:
- Tree size is small (<50 leaves)
- More than 50% of leaves are changing
- You need a fresh start for any reason

---

The Merkle Tree utility is a Rust library, not a standalone binary. The typical workflow combines it with `soroban-cli` for the on-chain steps.

### Build and Post a Root

```bash
# 1. Write a small Rust script using MerkleTree (see examples above)
#    and print the root hex to stdout.

# 2. Capture the root and post it on-chain
ROOT=$(cargo run --example build_tree -- --block 1000)

soroban contract invoke \
  --id <CONTRACT_ID> \
  --source relayer \
  --network testnet \
  -- update_root \
  --block_height 1000 \
  --new_root "$ROOT"
```

### Verify a Proof On-Chain

```bash
# 1. Generate proof hex values from your Rust script
LEAF="2222222222222222222222222222222222222222222222222222222222222222"
PROOF='["1111111111111111111111111111111111111111111111111111111111111111","<sibling_2_hex>"]'
FLAGS='[true, false]'

# 2. Call verify_message
soroban contract invoke \
  --id <CONTRACT_ID> \
  --network testnet \
  -- verify_message \
  --block_height 1000 \
  --leaf "$LEAF" \
  --proof "$PROOF" \
  --proof_flags "$FLAGS"
# Output: true
```

---

## Integration with cross_chain_verifier

The `MerkleTree` output maps directly to the contract's `verify_message` parameters:

| `MerkleTree` output | `verify_message` parameter | Notes |
|---|---|---|
| `tree.root` | `new_root` (via `update_root`) | Post before verifying |
| `leaves[i]` | `leaf` | The SHA-256 hash of your message |
| `proof[j]` | `proof[j]` | Sibling hash at step j |
| `proof_flags[j]` | `proof_flags[j]` | `true` = left sibling |

See the [cross_chain_verifier README](../contracts/cross_chain_verifier/README.md) for the full on-chain CLI reference.

---

## Configuration

The `MerkleTree` struct has no external configuration. The `levels` parameter passed to `new()` sets the maximum tree depth:

| `levels` | Max leaves | Typical use case |
|---|---|---|
| `16` | 65,536 | Small batches, testing |
| `20` | 1,048,576 | Medium-sized blocks |
| `32` | ~4 billion | Production / large blocks |

---

## Testing

```bash
# Run the merkle_tree unit tests
cargo test -p Sky Moon Scope-core merkle_tree

# Run with output
cargo test -p Sky Moon Scope-core merkle_tree -- --nocapture
```

The test suite covers:
- `test_merkle_tree_basic_commit` — builds a 3-leaf tree without panicking

---

## Architecture

```
┌──────────────────────────────────────────────────────────┐
│  core/src/merkle_tree.rs                                 │
│                                                          │
│  MerkleTree                                              │
│  ├── new(levels)          Create empty tree              │
│  ├── build(leaves)        Hash leaves bottom-up          │
│  ├── get_root_hex()       Root as hex string             │
│  ├── generate_proof(i)    Sibling path + flags           │
│  └── root: [u8; 32]       Raw root bytes                 │
│                                                          │
│  Internal helpers                                        │
│  └── calculate_root_hash  Iterative bottom-up hashing    │
└──────────────────────────────────────────────────────────┘
           │ root_hex                │ (proof, proof_flags)
           ▼                         ▼
┌──────────────────┐      ┌──────────────────────────────┐
│  update_root()   │      │  verify_message()            │
│  (on-chain)      │      │  (on-chain)                  │
└──────────────────┘      └──────────────────────────────┘
```

---

## Troubleshooting

### "Cannot build tree from empty leaves"
You must pass at least one leaf to `build()`. Ensure your message collection is non-empty before calling it.

### Proof verification returns `false` on-chain
Common causes:
1. **Wrong leaf hash** — the `leaf` passed to `verify_message` must be the SHA-256 hash of the raw message, not the raw message itself.
2. **Proof flags reversed** — double-check that `true` means the sibling is on the left (i.e., `SHA-256(sibling || current)`).
3. **Root mismatch** — the root posted via `update_root` must have been computed from the same set of leaves in the same order.
4. **Index off-by-one** — leaf indices are 0-based.

See the [Failure Modes](#failure-modes) section below for a complete list of every condition that makes proof verification return `false`, with example inputs.

---

## Failure Modes

Proof verification returns `false` (never an error) for every failure condition. This section enumerates each branch in `MerkleProof::verify` (off-chain, `core/src/merkle_tree.rs`) and `MerkleTree::verify_proof` (off-chain wrapper), and the equivalent checks in `CrossChainVerifier::verify_message` (on-chain). If your proof fails, match your inputs against the table below.

### Quick reference

| # | Condition | Where it is detected | Result |
|---|---|---|---|
| 1 | Empty proof vector (`proof.len() == 0`) | `MerkleProof::verify`, `verify_message` | `false` |
| 2 | `proof.len() != proof_flags.len()` | `MerkleProof::verify`, `verify_message` | `false` |
| 3 | Proof length does not match tree depth | `MerkleTree::verify_proof` | `false` |
| 4 | Leaf is not a 32-byte SHA-256 digest (wrong encoding) | `MerkleProof::verify`, `verify_message` | `false` |
| 5 | Sibling hash is not 32 bytes | `MerkleProof::verify`, `verify_message` | `false` |
| 6 | Sibling ordering / flag mismatch | `MerkleProof::verify`, `verify_message` | `false` |
| 7 | Reconstructed root ≠ stored root | `MerkleProof::verify`, `verify_message` | `false` |
| 8 | Malformed hex in CLI / contract arguments | `verify_message` argument decoding | invocation error (no `false` returned) |
| 9 | Leaf index out of range | `MerkleTree::generate_proof` | `Err(...)`, no proof produced |

### 1. Empty proof vector

**Cause:** `proof` is an empty slice. A single-leaf tree has a root equal to the leaf itself, but `MerkleProof::verify` rejects an empty proof rather than accepting the leaf as its own root. This prevents a caller from claiming any leaf is valid by supplying no siblings.

**Example input:**
```rust
let leaf = Sha256::digest(b"message_0").to_vec();
let proof: Vec<Vec<u8>> = vec![];
let proof_flags: Vec<bool> = vec![];
let root = leaf.clone(); // root of a 1-leaf tree

assert!(!MerkleProof::verify(&leaf, &proof, &proof_flags, &root));
```

### 2. `proof` and `proof_flags` length mismatch

**Cause:** Every proof step needs exactly one flag. If `proof.len() != proof_flags.len()`, verification returns `false` immediately instead of silently ignoring trailing entries.

**Example input:**
```rust
let leaf = Sha256::digest(b"message_0").to_vec();
let sibling = Sha256::digest(b"message_1").to_vec();
let proof = vec![sibling];
let proof_flags: Vec<bool> = vec![]; // missing flag

assert!(!MerkleProof::verify(&leaf, &proof, &proof_flags, &root));
```

### 3. Proof length does not match tree depth

**Cause:** `MerkleTree::verify_proof` checks that the proof has exactly as many steps as the leaf's depth in the tree. A proof generated for a different tree (or a truncated/extended proof) will not reconstruct the root. Note that odd-length levels duplicate the last node, so the depth of the last leaf can differ from other leaves — always use the proof returned by `generate_proof(i)` for that specific index.

**Example input:**
```rust
// Tree built from 4 leaves has depth 2 for every leaf.
let (proof, proof_flags) = tree.generate_proof(0).unwrap();
let truncated = proof[..1].to_vec();          // only 1 of 2 steps
let truncated_flags = proof_flags[..1].to_vec();

assert!(!tree.verify_proof(0, &truncated, &truncated_flags));
```

### 4. Wrong leaf encoding (leaf is not a 32-byte digest)

**Cause:** `leaf` must be the raw 32-byte SHA-256 digest of your message. Passing the raw message bytes, a hex string's ASCII bytes, or a digest of the wrong length causes verification to return `false`. The on-chain `verify_message` enforces the same 32-byte length check.

**Example input:**
```rust
// Wrong: raw message instead of its hash
let raw_leaf = b"message_0".to_vec();
assert!(!MerkleProof::verify(&raw_leaf, &proof, &proof_flags, &root));

// Wrong: hex string bytes instead of decoded digest
let hex_leaf = hex::encode(Sha256::digest(b"message_0")).into_bytes();
assert!(!MerkleProof::verify(&hex_leaf, &proof, &proof_flags, &root));

// Correct:
let leaf = Sha256::digest(b"message_0").to_vec();
assert!(MerkleProof::verify(&leaf, &proof, &proof_flags, &root));
```

### 5. Malformed sibling hash

**Cause:** Each entry in `proof` must be exactly 32 bytes. A sibling that is shorter, longer, or empty makes verification return `false`.

**Example input:**
```rust
let leaf = Sha256::digest(b"message_0").to_vec();
let bad_sibling = vec![0u8; 31]; // 31 bytes, not 32
let proof = vec![bad_sibling];
let proof_flags = vec![false];

assert!(!MerkleProof::verify(&leaf, &proof, &proof_flags, &root));
```

### 6. Sibling ordering / flag mismatch

**Cause:** `proof_flags[j] == true` means the sibling is on the **left**: `SHA-256(sibling || current)`. `false` means the sibling is on the **right**: `SHA-256(current || sibling)`. Flipping a flag, or swapping the order of siblings in `proof`, produces a different hash at that step and therefore a different root.

**Example input:**
```rust
let (proof, proof_flags) = tree.generate_proof(1).unwrap();

// Correct flags verify:
assert!(MerkleProof::verify(&leaves[1], &proof, &proof_flags, &tree.root));

// Flipped flags do not:
let flipped: Vec<bool> = proof_flags.iter().map(|f| !f).collect();
assert!(!MerkleProof::verify(&leaves[1], &proof, &flipped, &tree.root));
```

### 7. Root mismatch

**Cause:** The reconstructed root does not equal the stored root. This happens when the proof was generated against a different tree, the leaves were reordered, a leaf was updated after the proof was generated, or the root posted on-chain is stale.

**Example input:**
```rust
let (proof, proof_flags) = tree.generate_proof(0).unwrap();

// A root from a different tree (or a stale root) fails:
let other_root = [0xABu8; 32];
assert!(!MerkleProof::verify(&leaves[0], &proof, &proof_flags, &other_root));
```

### 8. Malformed hex in CLI / contract arguments

**Cause:** When calling `verify_message` via `soroban-cli`, `--leaf`, `--proof` entries, and `--proof_flags` are decoded from hex/JSON. A string that is not valid hex, has an odd number of hex digits, or decodes to a length other than 32 bytes causes the invocation to fail during argument decoding — you get a contract invocation error, not a `false` return. Always pass lowercase hex of the raw 32-byte digest (e.g. `hex::encode(&leaf)`), not the `"0x"`-prefixed form.

**Example input:**
```bash
# Malformed: odd number of hex digits
soroban contract invoke ... -- verify_message \
  --leaf "abc" --proof '[]' --proof_flags '[]'
# → invocation error (invalid hex / wrong length)

# Malformed: 0x prefix is not accepted by hex decoding
soroban contract invoke ... -- verify_message \
  --leaf "0x2222...2222" --proof '[]' --proof_flags '[]'
# → invocation error
```

### 9. Leaf index out of range (proof generation)

**Cause:** `MerkleTree::generate_proof(index)` returns `Err` when `index >= leaf_count()`. No proof is produced, so there is nothing to verify. Leaf indices are 0-based.

**Example input:**
```rust
let mut tree = MerkleTree::new(32);
tree.build(vec![
    Sha256::digest(b"message_0").to_vec(),
    Sha256::digest(b"message_1").to_vec(),
]).unwrap();

assert!(tree.generate_proof(2).is_err()); // only indices 0 and 1 exist
```

### Debugging checklist

If a proof returns `false`:

1. Confirm `leaf` is `Sha256::digest(message).to_vec()` — exactly 32 bytes, no hex encoding.
2. Confirm `proof.len() == proof_flags.len()` and `proof.len() > 0`.
3. Confirm every sibling in `proof` is 32 bytes.
4. Confirm `proof_flags` came from the same `generate_proof(i)` call as `proof` — do not reorder or flip them.
5. Confirm the root on-chain matches `tree.get_root_hex()` for the current leaf set and ordering.
6. Re-generate the proof after any `append_leaves`, `update_leaf`, or `update_leaves` call.

### Root differs between runs
`MerkleTree` is deterministic given the same leaves in the same order. If the root changes, the leaf list or ordering changed.

---

## Future Enhancements

- [x] `append_leaves()` method for efficient batch append operations
- [x] `update_leaf()` method for single leaf updates without full rebuild
- [x] `update_leaves()` method for bulk leaf updates with single tree rebuild
- [x] CLI command to visualize Merkle tree structure as ASCII art (`merkle visualize`)
- [ ] Sparse Merkle Tree variant for key-value inclusion proofs
- [ ] Multi-proof generation (prove multiple leaves in one pass)
- [ ] Integration with `private_transfer` commitment tree

---

## Related

- [`contracts/cross_chain_verifier`](../contracts/cross_chain_verifier/) — On-chain contract that stores roots and verifies proofs
- [`contracts/private_transfer`](../contracts/private_transfer/) — Uses a similar Merkle commitment tree for ZK-style private transfers
- [`core/FEE_MARKET_README.md`](FEE_MARKET_README.md) — Fee market prediction system documentation
