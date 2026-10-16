#!/usr/bin/env python3
"""Build the shared multi-validator genesis.json from wallet `show` dumps.

Reads each node's validator.txt (produced by `qantowallet show --validator`
plus the full show output for the allocation address), sorts allocations by
address (loader requirement), splits the sealed 21e9 supply evenly, and pins
all three validators (primary = node A, the rest as additionalValidators).
"""
import argparse
import json
import pathlib
import re

CHAIN_ID = 1234


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--infos", nargs="+", required=True,
                    help="paths to wallet show dumps (primary first)")
    ap.add_argument("--out", required=True)
    ap.add_argument("--chain-id", type=int, default=CHAIN_ID)
    args = ap.parse_args()

    entries = []
    for path in args.infos:
        txt = pathlib.Path(path).read_text()
        addr = re.search(r"Public Address:\s*([0-9a-f]{64})", txt).group(1)
        pk = re.search(r"Validator Public Key: ([0-9a-f]+)", txt).group(1)
        vid = re.search(r"Validator Id \(chain (\d+)\): ([0-9a-f]+)", txt)
        assert vid and int(vid.group(1)) == args.chain_id, f"{path}: chain-id mismatch"
        assert len(pk) == 3904, f"{path}: PQ public key must be 1952 bytes"
        entries.append((addr, pk, vid.group(2)))

    entries.sort(key=lambda e: e[0])
    n = len(entries)
    supply_each = 21_000_000_000 // n
    base_each = supply_each * 1_000_000_000
    total_base = base_each * n
    genesis = {
        "protocolVersion": 2,
        "networkId": "qanto-local-testnet",
        "chainId": args.chain_id,
        "genesisTimestamp": 1760534400,
        "genesisValidator": entries[0][2],
        "genesisValidatorPublicKey": entries[0][1],
        "contractAddress": "4a8d50f24c5ffec79ac665d123a3bdecacaa95f9f26751385a5a925c647bd394",
        "tokenomics": {
            "symbol": "QNTO",
            "maxSupply": "21000000000",
            "tokenDecimals": 9,
            "smallestUnitsPerQanto": "1000000000",
            "maxSupplyBaseUnits": "21000000000000000000",
        },
        "allocations": [
            {
                "address": addr,
                "accountPublicKey": pk,
                "amountQanto": str(supply_each),
                "amountBaseUnits": str(base_each),
                "role": "testnet-prefund",
            }
            for (addr, pk, _v) in entries
        ],
        "additionalValidators": [
            {"validatorId": v, "publicKey": pk} for (_a, pk, v) in entries[1:]
        ],
    }
    # base-unit conservation: 21e9 * 1e9 must equal the allocation total for
    # the even split (21e9 divisible by the node count used here).
    assert total_base == 21_000_000_000_000_000_000, total_base
    pathlib.Path(args.out).write_text(json.dumps(genesis, indent=2))
    print(f"genesis written: {args.out} ({n} allocations, {n} validators)")


if __name__ == "__main__":
    main()
