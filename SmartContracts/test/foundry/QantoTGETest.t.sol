// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {QantoTGE} from "../../contracts/QantoTGE.sol";
import {TestToken} from "./mocks/TestToken.sol";

/**
 * @notice A malicious owner that re-enters `withdrawETH` during the ETH
 *         transfer it receives.
 */
contract ReentrantOwner {
    QantoTGE public tge;
    uint256 public reentryCount;
    bool public reentryObserved;

    constructor(address tgeAddress) {
        tge = QantoTGE(tgeAddress);
    }

    receive() external payable {
        // Re-enter the withdrawal while the first call is still executing.
        // The attempt is counted unconditionally so the test can assert that
        // the re-entrant call WAS tried and was BLOCKED.
        if (reentryCount < 3) {
            ++reentryCount;
            try tge.withdrawETH() {
                reentryObserved = true;
            } catch {
                // A blocked re-entry is the CORRECT behaviour.
            }
        }
    }
}

/**
 * @notice Foundry tests for the Qanto token generation event contract.
 *
 * @dev The critical property is the REENTRANCY GUARD on `withdrawETH`.
 *      That function sends the contract's native balance to the owner, and
 *      the owner may be a contract. Without `nonReentrant`, a reentrant call
 *      could move the same balance twice. `buyTokens` already carried the
 *      guard; `withdrawETH` did not.
 */
contract QantoTGETest is Test {
    QantoTGE internal tge;
    TestToken internal token;
    ReentrantOwner internal attacker;

    address internal owner = address(0xA11CE);
    address internal alice = address(0xA11CE);

    function setUp() public {
        token = new TestToken("Qanto", "QANTO", 9);
        tge = new QantoTGE(address(token));
        // 1 ETH buys 10,000 QANTO at 9 decimals = 10_000 * 1e9 base units.
        // Fund well above that so the purchase can settle.
        token.mint(address(tge), 1e18);
    }

    function test_BuyTokensTransfersTheExpectedAmount() public {
        tge.togglePresale();

        uint256 msgValue = 1 ether;
        uint256 expected = (msgValue * 10000 * 1e9) / 1e18;

        vm.deal(alice, 10 ether);
        vm.prank(alice);
        tge.buyTokens{value: msgValue}();

        assertEq(token.balanceOf(alice), expected);
        assertEq(tge.totalRaised(), msgValue);
    }

    function test_BuyTokensRevertsWhenThePresaleIsInactive() public {
        vm.deal(alice, 10 ether);
        vm.prank(alice);
        vm.expectRevert("TGE is not active.");
        tge.buyTokens{value: 1 ether}();
    }

    function test_OnlyOwnerCanWithdraw() public {
        vm.prank(alice);
        vm.expectRevert();
        tge.withdrawETH();
    }

    /**
     * @notice A reentrant owner MUST NOT be able to drain the contract twice.
     * @dev The owner is a contract that re-enters `withdrawETH` when it
     *      receives the ETH. With the `nonReentrant` guard in place, the
     *      re-entrant call is rejected and the balance leaves exactly once.
     */
    function test_WithdrawIsNotReentrant() public {
        // Deploy a TGE whose owner is the attacker contract.
        vm.startPrank(owner);
        QantoTGE victim = new QantoTGE(address(token));
        vm.stopPrank();

        attacker = new ReentrantOwner(address(victim));

        // Take ownership of the victim TGE so the attacker contract is the
        // owner that receives the withdrawal. QantoTGE uses one-step Ownable.
        vm.prank(owner);
        victim.transferOwnership(address(attacker));

        // Fund the victim and give it a balance to withdraw.
        vm.deal(address(victim), 10 ether);

        uint256 balanceBefore = address(victim).balance;
        assertEq(balanceBefore, 10 ether);

        // The attacker (now owner) withdraws. The re-entrant call inside the
        // transfer must be blocked by the guard.
        vm.prank(address(attacker));
        victim.withdrawETH();

        // The whole balance left exactly once and the contract is empty.
        assertEq(address(victim).balance, 0, "balance must leave exactly once");
        assertEq(address(attacker).balance, balanceBefore, "attacker received it once");
        assertEq(attacker.reentryCount(), 1, "the reentrant call was attempted");
        assertFalse(attacker.reentryObserved(), "the reentrant call must be blocked");
    }
}
