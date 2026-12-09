"""Deterministic fixture generators for the tx A/B benchmark harness."""

from __future__ import annotations

from pathlib import Path


def _build_pricing_module() -> str:
    """Generate a ~300-line pricing module with a bug in calculate_order_total."""
    lines: list[str] = [
        '"""Order pricing, shipping, loyalty, and tax calculation utilities."""',
        "",
        "from __future__ import annotations",
        "",
        "from dataclasses import dataclass",
        "",
        "DEFAULT_CURRENCY = 'USD'",
        "FREE_SHIPPING_THRESHOLD = 100.0",
        "STANDARD_SHIPPING_FEE = 9.95",
        "EXPRESS_SHIPPING_FEE = 24.95",
        "HANDLING_SURCHARGE = 2.50",
        "MAX_LOYALTY_RATE = 0.25",
        "",
        "",
        "@dataclass(frozen=True)",
        "class LineItem:",
        "    sku: str",
        "    unit_price: float",
        "    quantity: int",
        "    weight_kg: float = 0.5",
        "    taxable: bool = True",
        "",
        "",
    ]

    # Add realistic helper functions before the target function (~130 lines).
    for idx in range(1, 13):
        lines.extend(
            [
                f"def tier_{idx:02d}_markup(base_price: float, units: int) -> float:",
                f'    """Compute tier {idx:02d} volume markup for catalog pricing."""',
                "    if units <= 0:",
                "        return 0.0",
                f"    factor = 1.0 + ({idx} * 0.005)",
                f"    if units >= {idx * 10}:",
                "        factor -= 0.02",
                "    return round(base_price * factor, 2)",
                "",
                "",
            ]
        )

    # Target function around line ~145.
    lines.extend(
        [
            "def calculate_order_total(items: list[LineItem], tax_rate: float = 0.0, discount_pct: float = 0.0) -> float:",
            '    """Return the final order total for a list of line items."""',
            "    subtotal = sum(item.unit_price * item.quantity for item in items)",
            "    taxed = subtotal * (1.0 + tax_rate)",
            "    discounted = taxed * (1.0 - discount_pct / 100.0)",
            "    return discounted",
            "",
            "",
        ]
    )

    # Add realistic helper functions after the target function (~140 lines).
    for idx in range(1, 14):
        lines.extend(
            [
                f"def shipping_zone_{idx:02d}_rate(weight_kg: float, express: bool = False) -> float:",
                f'    """Estimate shipping fee for zone {idx:02d}."""',
                "    if weight_kg <= 0:",
                "        return 0.0",
                f"    base = STANDARD_SHIPPING_FEE + ({idx} * 0.75)",
                "    if express:",
                "        base += EXPRESS_SHIPPING_FEE - STANDARD_SHIPPING_FEE",
                "    return round(base + weight_kg * 1.2, 2)",
                "",
                "",
            ]
        )

    lines.extend(
        [
            "def estimate_loyalty_credit(subtotal: float, tier_level: int) -> float:",
            '    """Return loyalty credit capped at MAX_LOYALTY_RATE."""',
            "    rate = min(max(tier_level, 0) * 0.03, MAX_LOYALTY_RATE)",
            "    return round(subtotal * rate, 2)",
            "",
        ]
    )
    return "\n".join(lines)


def _build_pricing_tests() -> str:
    return "\n".join(
        [
            "import unittest",
            "",
            "import pricing",
            "",
            "",
            "class PricingTests(unittest.TestCase):",
            "    def test_discount_applied_before_tax_and_rounded(self) -> None:",
            "        items = [",
            "            pricing.LineItem(sku='A1', unit_price=33.33, quantity=3),",
            "            pricing.LineItem(sku='B2', unit_price=10.01, quantity=1),",
            "        ]",
            "        # subtotal = 110.00; 10% discount -> 99.00; 8.25% tax -> 107.1675 -> 107.17",
            "        total = pricing.calculate_order_total(items, tax_rate=0.0825, discount_pct=10.0)",
            "        self.assertEqual(total, 107.17)",
            "",
            "    def test_discount_clamped_to_valid_range(self) -> None:",
            "        items = [pricing.LineItem(sku='C3', unit_price=50.0, quantity=2)]",
            "        self.assertEqual(",
            "            pricing.calculate_order_total(items, tax_rate=0.1, discount_pct=150.0),",
            "            0.0,",
            "        )",
            "        self.assertEqual(",
            "            pricing.calculate_order_total(items, tax_rate=0.1, discount_pct=-20.0),",
            "            110.0,",
            "        )",
            "",
            "    def test_surrounding_helpers_unchanged(self) -> None:",
            "        self.assertEqual(pricing.tier_01_markup(100.0, 5), 100.5)",
            "        self.assertEqual(pricing.shipping_zone_01_rate(2.0), 13.1)",
            "        self.assertEqual(pricing.estimate_loyalty_credit(200.0, 2), 12.0)",
            "",
            "",
            "if __name__ == '__main__':",
            "    unittest.main()",
            "",
        ]
    )


def _build_normalize_module() -> str:
    """Generate a ~280-line text normalization module with normalize_slug."""
    lines: list[str] = [
        '"""String normalization and identifier formatting helpers."""',
        "",
        "from __future__ import annotations",
        "",
        "import re",
        "",
        "WHITESPACE_RE = re.compile(r'\\s+')",
        "NON_ALNUM_RE = re.compile(r'[^a-z0-9]+')",
        "",
        "",
    ]

    for idx in range(1, 16):
        lines.extend(
            [
                f"def trim_field_{idx:02d}(value: str, max_len: int = {20 + idx * 4}) -> str:",
                f'    """Collapse whitespace and cap field {idx:02d} length."""',
                "    cleaned = WHITESPACE_RE.sub(' ', value.strip())",
                "    if len(cleaned) <= max_len:",
                "        return cleaned",
                "    return cleaned[:max_len].rstrip()",
                "",
                "",
            ]
        )

    lines.extend(
        [
            "def normalize_slug(text: str) -> str:",
            '    """Convert arbitrary text into a lowercase hyphenated slug."""',
            "    lowered = text.strip().lower()",
            "    collapsed = NON_ALNUM_RE.sub('-', lowered)",
            "    return collapsed.strip('-')",
            "",
            "",
        ]
    )

    for idx in range(1, 18):
        lines.extend(
            [
                f"def format_badge_{idx:02d}(label: str, count: int) -> str:",
                f'    """Format compact badge string variant {idx:02d}."""',
                "    safe = WHITESPACE_RE.sub('_', label.strip().upper())",
                "    if count <= 0:",
                "        return safe",
                f"    return f'{{safe}}:{idx:02d}:{{count}}'",
                "",
                "",
            ]
        )

    return "\n".join(lines)


def _build_catalog_module() -> str:
    lines: list[str] = [
        '"""Catalog item helpers."""',
        "",
        "from __future__ import annotations",
        "",
        "from normalize import normalize_slug",
        "",
        "",
        "def product_path(category: str, title: str) -> str:",
        '    """Build a canonical catalog path for a product."""',
        "    cat = normalize_slug(category)",
        "    name = normalize_slug(title)",
        "    return f'/catalog/{cat}/{name}'",
        "",
        "",
    ]
    for idx in range(1, 8):
        lines.extend(
            [
                f"def catalog_rank_{idx:02d}(score: float, featured: bool = False) -> float:",
                f'    """Rank score helper {idx:02d}."""',
                f"    bonus = {idx * 0.5} if featured else 0.0",
                "    return round(score + bonus, 2)",
                "",
                "",
            ]
        )
    return "\n".join(lines)


def _build_routes_module() -> str:
    lines: list[str] = [
        '"""HTTP route builders."""',
        "",
        "from __future__ import annotations",
        "",
        "from normalize import normalize_slug",
        "",
        "",
        "def collection_url(org: str, collection: str) -> str:",
        '    """Build a collection route URL."""',
        "    org_slug = normalize_slug(org)",
        "    col_slug = normalize_slug(collection)",
        "    return f'https://example.test/{org_slug}/collections/{col_slug}'",
        "",
        "",
    ]
    for idx in range(1, 8):
        lines.extend(
            [
                f"def route_cache_ttl_{idx:02d}(authenticated: bool) -> int:",
                f'    """Return cache TTL in seconds for route group {idx:02d}."""',
                "    if authenticated:",
                "        return 0",
                f"    return {idx * 60}",
                "",
                "",
            ]
        )
    return "\n".join(lines)


def _build_rename_tests() -> str:
    return "\n".join(
        [
            "from pathlib import Path",
            "import unittest",
            "",
            "import catalog",
            "import normalize",
            "import routes",
            "",
            "",
            "class MultiFileRenameTests(unittest.TestCase):",
            "    def test_symbol_renamed_everywhere(self) -> None:",
            "        self.assertTrue(hasattr(normalize, 'canonicalize_slug'))",
            "        self.assertFalse(hasattr(normalize, 'normalize_slug'))",
            "        root = Path(__file__).resolve().parent.parent",
            "        for name in ('normalize.py', 'catalog.py', 'routes.py'):",
            "            content = (root / name).read_text(encoding='utf-8')",
            "            self.assertNotIn('normalize_slug', content, f'leftover in {name}')",
            "",
            "    def test_callers_work(self) -> None:",
            "        self.assertEqual(normalize.canonicalize_slug('Hello, World!'), 'hello-world')",
            "        self.assertEqual(",
            "            catalog.product_path('Home & Garden', 'Ceramic Mug'),",
            "            '/catalog/home-garden/ceramic-mug',",
            "        )",
            "        self.assertEqual(",
            "            routes.collection_url('Acme Corp', 'Winter Sale 2026'),",
            "            'https://example.test/acme-corp/collections/winter-sale-2026',",
            "        )",
            "",
            "",
            "if __name__ == '__main__':",
            "    unittest.main()",
            "",
        ]
    )


def _build_pipeline_module() -> str:
    """Generate a ~300-line pipeline module with parse_kv_pairs to move out."""
    lines: list[str] = [
        '"""Data ingestion pipeline stages."""',
        "",
        "from __future__ import annotations",
        "",
        "from parsers import parse_bool, parse_csv_line",
        "",
        "",
    ]

    for idx in range(1, 14):
        lines.extend(
            [
                f"def stage_{idx:02d}_transform(records: list[str]) -> list[str]:",
                f'    """Apply pipeline stage {idx:02d} normalization."""',
                "    out: list[str] = []",
                "    for row in records:",
                "        stripped = row.strip()",
                "        if stripped:",
                f"            out.append(f's{idx:02d}:{{stripped}}')",
                "    return out",
                "",
                "",
            ]
        )

    lines.extend(
        [
            "def parse_kv_pairs(raw: str) -> dict[str, str]:",
            '    """Parse semicolon-delimited key=value pairs into a dictionary."""',
            "    result: dict[str, str] = {}",
            "    for chunk in raw.split(';'):",
            "        part = chunk.strip()",
            "        if not part or '=' not in part:",
            "            continue",
            "        key, value = part.split('=', 1)",
            "        result[key.strip()] = value.strip()",
            "    return result",
            "",
            "",
            "def load_config_block(header_csv: str, body: str) -> dict[str, object]:",
            '    """Combine CSV header flags with key=value body entries."""',
            "    fields = parse_csv_line(header_csv)",
            "    enabled = parse_bool(fields[1]) if len(fields) > 1 else False",
            "    return {",
            "        'name': fields[0] if fields else '',",
            "        'enabled': enabled,",
            "        'settings': parse_kv_pairs(body),",
            "    }",
            "",
            "",
        ]
    )

    for idx in range(1, 14):
        lines.extend(
            [
                f"def metric_bucket_{idx:02d}(values: list[int]) -> int:",
                f'    """Aggregate bucket {idx:02d} totals."""',
                "    total = 0",
                "    for val in values:",
                f"        if val >= {idx}:",
                "            total += val",
                "    return total",
                "",
                "",
            ]
        )

    return "\n".join(lines)


def _build_parsers_module() -> str:
    lines: list[str] = [
        '"""Low-level text parsers shared across ingestion stages."""',
        "",
        "from __future__ import annotations",
        "",
        "",
        "def parse_csv_line(line: str) -> list[str]:",
        '    """Split a simple comma-separated line and trim items."""',
        "    return [part.strip() for part in line.split(',') if part.strip()]",
        "",
        "",
        "def parse_bool(raw: str) -> bool:",
        '    """Interpret common truthy string literals."""',
        "    return raw.strip().lower() in {'1', 'true', 'yes', 'on'}",
        "",
        "",
        "def parse_int_list(raw: str) -> list[int]:",
        '    """Parse comma-separated integers, skipping blank tokens."""',
        "    return [int(part.strip()) for part in raw.split(',') if part.strip()]",
        "",
        "",
        "def parse_tags(raw: str) -> tuple[str, ...]:",
        '    """Return deduplicated sorted tags from a comma-separated string."""',
        "    items = {part.strip().lower() for part in raw.split(',') if part.strip()}",
        "    return tuple(sorted(items))",
        "",
        "",
        "def parse_header_pair(line: str) -> tuple[str, str]:",
        '    """Split a colon-delimited header line into (name, value)."""',
        "    if ':' not in line:",
        "        return (line.strip(), '')",
        "    name, value = line.split(':', 1)",
        "    return (name.strip(), value.strip())",
        "",
    ]
    return "\n".join(lines)


def _build_move_tests() -> str:
    return "\n".join(
        [
            "from pathlib import Path",
            "import unittest",
            "",
            "import parsers",
            "import pipeline",
            "",
            "",
            "class BlockMoveTests(unittest.TestCase):",
            "    def test_helper_moved_to_parsers(self) -> None:",
            "        self.assertTrue(hasattr(parsers, 'parse_kv_pairs'))",
            "        self.assertEqual(parsers.parse_kv_pairs.__module__, 'parsers')",
            "        root = Path(__file__).resolve().parent.parent",
            "        pipeline_src = (root / 'pipeline.py').read_text(encoding='utf-8')",
            "        self.assertNotIn('def parse_kv_pairs', pipeline_src)",
            "",
            "    def test_pipeline_uses_imported_helper(self) -> None:",
            "        cfg = pipeline.load_config_block('ingest, true', 'mode=fast; retries=3')",
            "        self.assertEqual(",
            "            cfg,",
            "            {",
            "                'name': 'ingest',",
            "                'enabled': True,",
            "                'settings': {'mode': 'fast', 'retries': '3'},",
            "            },",
            "        )",
            "",
            "    def test_parsers_helper_direct(self) -> None:",
            "        self.assertEqual(",
            "            parsers.parse_kv_pairs('a=1; b = two ; invalid'),",
            "            {'a': '1', 'b': 'two'},",
            "        )",
            "",
            "",
            "if __name__ == '__main__':",
            "    unittest.main()",
            "",
        ]
    )


FIXTURE_BUILDERS = {
    "single_fn_edit": lambda: {
        "pricing.py": _build_pricing_module(),
        "tests/test_pricing.py": _build_pricing_tests(),
    },
    "multi_file_rename": lambda: {
        "normalize.py": _build_normalize_module(),
        "catalog.py": _build_catalog_module(),
        "routes.py": _build_routes_module(),
        "tests/test_rename.py": _build_rename_tests(),
    },
    "block_move": lambda: {
        "pipeline.py": _build_pipeline_module(),
        "parsers.py": _build_parsers_module(),
        "tests/test_move.py": _build_move_tests(),
    },
}


def materialize_fixture(fixture_name: str, dest_dir: Path) -> dict[str, Path]:
    """Write all files for a named fixture into dest_dir."""
    if fixture_name not in FIXTURE_BUILDERS:
        raise KeyError(f"unknown fixture: {fixture_name}")
    files = FIXTURE_BUILDERS[fixture_name]()
    written: dict[str, Path] = {}
    for rel_path, content in files.items():
        target = dest_dir / rel_path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
        written[rel_path] = target
    return written
