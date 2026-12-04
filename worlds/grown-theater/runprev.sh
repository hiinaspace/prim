set -e
mkdir -p /w/out
uv run --quiet --with numpy --with scipy --with matplotlib python worlds/grown-theater/preview_sections.py "$@"
