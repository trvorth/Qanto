// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

/**
 * @notice Arbitrary target a governance proposal can mutate, so the
 *         end-to-end test can observe state actually changing after the
 *         proposal has travelled propose -> vote -> queue -> timelock ->
 *         execute (QCP-023 §6.3 execution flow).
 */
contract GovernanceTargetMock {
    uint256 public count;
    address public lastCaller;

    function setCount(uint256 newCount) external payable {
        count = newCount;
        lastCaller = msg.sender;
    }
}
