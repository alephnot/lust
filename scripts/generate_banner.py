#!/usr/bin/env python3
"""Generate and validate assets/banner.svg from Cargo.toml and ROADMAP.md."""

from __future__ import annotations

import argparse
import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path
from xml.sax.saxutils import escape

ROOT = Path(__file__).resolve().parent.parent
CARGO_TOML = ROOT / "Cargo.toml"
ROADMAP_MD = ROOT / "ROADMAP.md"
BANNER_SVG = ROOT / "assets" / "banner.svg"

SECTION_RE = re.compile(r"^##\s+`v(\d+)\.(\d+)(?:\.(\d+|x))?`")
DONE_RE = re.compile(r"^- \[x\] ", re.IGNORECASE)
TODO_RE = re.compile(r"^- \[ \] ")


def read_cargo_version(path: Path) -> tuple[int, int, int]:
    text = path.read_text(encoding="utf-8")
    try:
        import tomllib

        raw = tomllib.loads(text)["package"]["version"]
    except ModuleNotFoundError:
        match = re.search(r'(?m)^version\s*=\s*"([^"]+)"', text)
        if not match:
            raise SystemExit(f"could not find package.version in {path}")
        raw = match.group(1)
    parts = [int(p) for p in raw.split(".")[:3]]
    while len(parts) < 3:
        parts.append(0)
    return (parts[0], parts[1], parts[2])


def parse_roadmap_sections(path: Path) -> list[tuple[tuple[int, int, int], str, int, int]]:
    sections: list[tuple[tuple[int, int, int], str, int, int]] = []
    cur_ver: tuple[int, int, int] | None = None
    cur_label = ""
    done = 0
    todo = 0
    for line in path.read_text(encoding="utf-8").splitlines():
        heading = SECTION_RE.match(line)
        if heading:
            if cur_ver is not None:
                sections.append((cur_ver, cur_label, done, todo))
            major, minor, patch = int(heading.group(1)), int(heading.group(2)), heading.group(3)
            cur_ver = (major, minor, int(patch) if patch and patch.isdigit() else 0)
            cur_label = f"v{major}.{minor}.{patch}" if patch else f"v{major}.{minor}"
            done = 0
            todo = 0
        elif cur_ver is not None:
            if DONE_RE.match(line):
                done += 1
            elif TODO_RE.match(line):
                todo += 1
    if cur_ver is not None:
        sections.append((cur_ver, cur_label, done, todo))
    return sections


def compute_version_label(cargo_ver: tuple[int, int, int], sections: list[tuple[tuple[int, int, int], str, int, int]]) -> str:
    in_flight = [
        (ver, label, done, todo)
        for ver, label, done, todo in sections
        if ver > cargo_ver and done > 0
    ]
    if in_flight:
        _, label, _, todo = max(in_flight, key=lambda item: item[0])
        return f"{label}-dev" if todo > 0 else label
    return f"v{cargo_ver[0]}.{cargo_ver[1]}.{cargo_ver[2]}"


def xml_text(text: str) -> str:
    return escape(text).replace("·", "&#183;")


def pill_width(label: str) -> int:
    # Monospace 13px glyphs are ~7.8px wide; add generous horizontal padding.
    return max(136, round(len(label) * 8.2 + 48))


def render_pills(pills: list[tuple[str, str]]) -> list[str]:
    gap = 16
    widths = [pill_width(label) for label, _ in pills]
    total = sum(widths) + gap * (len(widths) - 1)
    x = -total / 2
    lines: list[str] = []
    for (label, color), width in zip(pills, widths):
        rx = int(round(x))
        cx = int(round(x + width / 2))
        lines.append(
            f'<rect x="{rx}" y="-14" width="{width}" height="28" rx="14" fill="#1e293b" stroke="#334155"/>'
            f'<text x="{cx}" y="5" fill="{color}">{xml_text(label)}</text>'
        )
        x += width + gap
    return lines


def generate_svg(version_label: str) -> str:
    pills = [
        (version_label, "#f8fafc"),
        ("Rust ownership", "#7dd3fc"),
        ("JSON · MCP · LSP", "#fdba74"),
        ("Zero hidden GC", "#86efac"),
    ]
    pill_lines = "\n".join(render_pills(pills))
    svg = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1200 320" width="1200" height="320">\n'
        "<defs>\n"
        '<linearGradient id="bg" x1="0%" y1="0%" x2="100%" y2="100%">'
        '<stop offset="0%" stop-color="#0b1020"/>'
        '<stop offset="50%" stop-color="#131a2e"/>'
        '<stop offset="100%" stop-color="#1b1429"/>'
        "</linearGradient>\n"
        '<linearGradient id="accent" x1="0%" y1="0%" x2="100%" y2="0%">'
        '<stop offset="0%" stop-color="#f97316"/>'
        '<stop offset="50%" stop-color="#fb923c"/>'
        '<stop offset="100%" stop-color="#facc15"/>'
        "</linearGradient>\n"
        '<linearGradient id="paren" x1="0%" y1="0%" x2="0%" y2="100%">'
        '<stop offset="0%" stop-color="#38bdf8" stop-opacity=".9"/>'
        '<stop offset="100%" stop-color="#818cf8" stop-opacity=".6"/>'
        "</linearGradient>\n"
        '<radialGradient id="glow" cx="50%" cy="50%" r="55%">'
        '<stop offset="0%" stop-color="#f97316" stop-opacity=".16"/>'
        '<stop offset="100%" stop-color="#0b1020" stop-opacity="0"/>'
        "</radialGradient>\n"
        "</defs>\n"
        '<rect width="1200" height="320" rx="18" fill="url(#bg)"/>\n'
        '<rect width="1200" height="320" rx="18" fill="url(#glow)"/>\n'
        '<rect x="1" y="1" width="1198" height="318" rx="17" fill="none" stroke="#2d3752" stroke-width="1.5"/>\n'
        '<g fill="#26314f" opacity=".45">\n'
        '<circle cx="60" cy="48" r="1.5"/><circle cx="120" cy="48" r="1.5"/><circle cx="180" cy="48" r="1.5"/>\n'
        '<circle cx="1020" cy="48" r="1.5"/><circle cx="1080" cy="48" r="1.5"/><circle cx="1140" cy="48" r="1.5"/>\n'
        '<circle cx="60" cy="272" r="1.5"/><circle cx="120" cy="272" r="1.5"/><circle cx="180" cy="272" r="1.5"/>\n'
        '<circle cx="1020" cy="272" r="1.5"/><circle cx="1080" cy="272" r="1.5"/><circle cx="1140" cy="272" r="1.5"/>\n'
        "</g>\n"
        '<g font-family="ui-monospace,SFMono-Regular,Menlo,Monaco,Consolas,monospace" text-anchor="middle">\n'
        '<text x="190" y="208" font-size="168" font-weight="300" fill="url(#paren)">(</text>\n'
        '<text x="1010" y="208" font-size="168" font-weight="300" fill="url(#paren)">)</text>\n'
        '<text x="600" y="158" font-size="108" font-weight="800" letter-spacing="10" fill="url(#accent)">LUST</text>\n'
        '<g transform="translate(600,268)" font-size="13">\n'
        f"{pill_lines}\n"
        "</g>\n"
        "</g>\n"
        '<g font-family="ui-sans-serif,system-ui,-apple-system,Segoe UI,Roboto,sans-serif" text-anchor="middle">\n'
        '<text x="600" y="208" font-size="22" font-weight="500" letter-spacing="1.2" fill="#cbd5e1">'
        "A Rust-native, agent-first Lisp</text>\n"
        '<text x="600" y="234" font-size="14" letter-spacing=".4" fill="#94a3b8">'
        "Homoiconic syntax &#183; Explicit ownership &#183; Proper tail calls &#183; Machine-first protocol</text>\n"
        "</g>\n"
        "</svg>\n"
    )
    ET.fromstring(svg)
    return svg


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="fail if assets/banner.svg is out of date")
    parser.add_argument("--stdout", action="store_true", help="print generated SVG instead of writing")
    args = parser.parse_args()

    cargo_ver = read_cargo_version(CARGO_TOML)
    sections = parse_roadmap_sections(ROADMAP_MD)
    version_label = compute_version_label(cargo_ver, sections)
    svg = generate_svg(version_label)

    if args.stdout:
        sys.stdout.write(svg)
        return 0
    if args.check:
        current = BANNER_SVG.read_text(encoding="utf-8") if BANNER_SVG.exists() else ""
        if current != svg:
            print(
                f"assets/banner.svg is out of date (expected version pill '{version_label}'); "
                "run python3 scripts/generate_banner.py",
                file=sys.stderr,
            )
            return 1
        print(f"banner ok ({version_label})")
        return 0

    BANNER_SVG.write_text(svg, encoding="utf-8")
    print(f"wrote {BANNER_SVG.relative_to(ROOT)} ({version_label}, {len(svg)} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
