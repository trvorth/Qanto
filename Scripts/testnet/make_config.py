#!/usr/bin/env python3
"""Build one node's config.toml from the serialized Config::default() template.

The template is produced by `cargo run --release -p qanto --example
dump_default_config` (never hand-write config fields — the schema is
deny_unknown_fields and drifts between versions). This script patches only
the identity/port fields, exactly like the first-run bootstrap would.
"""
import argparse
import pathlib
import re
import sys

TEMPLATE = pathlib.Path(__file__).resolve().parent.parent / "default-config.toml"


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--template", type=pathlib.Path, default=TEMPLATE)
    ap.add_argument("--validator-id", required=True)
    ap.add_argument("--manifest", required=True)
    ap.add_argument("--api", required=True)
    ap.add_argument("--p2p", type=int, required=True)
    ap.add_argument("--grpc", required=True)
    ap.add_argument("--peers", default="", help="comma list of peer multiaddrs")
    ap.add_argument("--out", required=True)
    args = ap.parse_args()

    src = args.template.read_text()

    def set_field(text, key, value):
        # top-level key = value (before the first [section])
        pattern = re.compile(rf"^{key} = .*$", re.M)
        if not pattern.search(text):
            sys.exit(f"template has no top-level field {key}")
        return pattern.sub(f"{key} = {value}", text, count=1)

    text = set_field(src, "p2p_address", f'"/ip4/127.0.0.1/tcp/{args.p2p}/ws"')
    text = set_field(text, "api_address", f'"127.0.0.1:{args.api}"')
    text = set_field(text, "network_id", '"qanto-local-testnet"')
    text = set_field(text, "genesis_validator", f'"{args.validator_id}"')

    # genesis_manifest_hash is Option<String>: in TOML a present Option is the
    # plain string (NOT Rust's Some(...) — that is invalid TOML), and a None
    # serializes to an absent line. The default template has None -> absent.
    if "genesis_manifest_hash" not in text:
        text = re.sub(
            r"^(genesis_validator = .*)$",
            r'\1\ngenesis_manifest_hash = "' + args.manifest + '"',
            text,
            count=1,
            flags=re.M,
        )
    else:
        text = re.sub(
            r"^genesis_manifest_hash = .*$",
            f'genesis_manifest_hash = "{args.manifest}"',
            text,
            count=1,
            flags=re.M,
        )

    text = re.sub(
        r"^\[rpc\]\naddress = .*$",
        f'[rpc]\naddress = "127.0.0.1:{args.grpc}"',
        text,
        count=1,
        flags=re.M,
    )
    text = re.sub(r"^level = .*$", 'level = "info"', text, count=1, flags=re.M)
    # The testnet fleet runs the DECOUPLED producer (leader-schedule block
    # production); the default "solo" is the PoW miner and never mints here.
    # The block-creation task only spawns under mining_enabled=true (node.rs
    # 2195) — the decoupled producer is then forced inside.
    text = re.sub(
        r"^producer_type = .*$", 'producer_type = "decoupled"', text, count=1, flags=re.M
    )
    text = re.sub(r"^mining_enabled = .*$", "mining_enabled = true", text, count=1, flags=re.M)
    peers = [p.strip() for p in args.peers.split(",") if p.strip()]
    peers_toml = "[" + ", ".join(f'"{p}"' for p in peers) + "]"
    text = set_field(text, "peers", peers_toml)

    pathlib.Path(args.out).write_text(text)
    print(f"config written: {args.out}")


if __name__ == "__main__":
    main()
