#[path = "../src/merkle_tree.rs"]
mod merkle_tree;

use merkle_tree::MerkleTree;

#[test]
fn test_single_leaf_tree_builds() {
    // Acceptance Criterion 1: Test builds a one-leaf tree and verifies the proof returns true
    let mut tree = MerkleTree::new(32);
    let leaves = vec![b"single_leaf".to_vec()];
    assert!(tree.build(leaves).is_ok(), "tree should build successfully");
    assert_eq!(tree.leaf_count(), 1);
    
    let proof = tree.generate_proof(0).expect("proof should be generated for single leaf");
    assert!(proof.verify(), "proof should verify for single-leaf tree");
    assert!(MerkleTree::verify_proof(&proof, &tree.root), "verify_proof should return true");
}

#[test]
fn test_single_leaf_tampered_proof_fails() {
    // Acceptance Criterion 2: Test modifies the leaf and verifies the proof returns false
    let mut tree = MerkleTree::new(32);
    let leaves = vec![b"single_leaf".to_vec()];
    tree.build(leaves).expect("tree should build");
    
    let mut proof = tree.generate_proof(0).expect("proof should be generated");
    
    // Tamper with the leaf hash
    proof.leaf_hash[0] ^= 0xff;
    
    // Verification must now fail
    assert!(!proof.verify(), "proof should not verify after tampering with leaf_hash");
    assert!(!MerkleTree::verify_proof(&proof, &tree.root), "verify_proof should return false after tampering");
}
