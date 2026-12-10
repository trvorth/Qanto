// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {QantoBridge} from "../../contracts/QantoBridge.sol";
import {MockToken} from "./mocks/MockToken.sol";

/// Confirms QantoBridge.releaseDigest implements the documented domain-separated
/// formula (QCP-034). The Rust side reproduces this byte-for-byte in
/// qanto-relayer/src/release_digest.rs (see release_digest_matches_solidity).
contract QantoBridgeDigestConformanceTest is Test {
    function test_ReleaseDigest_MatchesDocumentedFormula() public {
        address admin = address(0xA11CE);
        address[] memory committee = new address[](1);
        committee[0] = vm.addr(0xC0FFEE01);
        QantoBridge bridge = new QantoBridge(admin, 1234, committee);
        MockToken token = new MockToken("Qanto", "QANTO", 9);

        address recipient = address(0xB0B);
        uint256 amount = 1_000_000_000;
        bytes32 sourceTxHash = keccak256("sourcetx");
        uint256 nonce = 7;

        bytes32 rt = bridge.RELEASE_TYPEHASH();
        bytes32 dst = bridge.DOMAIN_SEPARATOR_TYPEHASH();
        bytes32 ds = keccak256(abi.encode(dst, address(bridge), block.chainid));
        bytes32 sh = keccak256(abi.encode(rt, address(token), recipient, amount, uint256(1234), sourceTxHash, nonce));
        bytes32 expected = keccak256(abi.encodePacked(ds, sh));

        assertEq(
            expected,
            bridge.releaseDigest(address(token), recipient, amount, sourceTxHash, nonce),
            "releaseDigest must equal the documented domain-separated formula"
        );
    }
}
