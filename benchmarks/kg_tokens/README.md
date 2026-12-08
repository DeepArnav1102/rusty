# `kg` Token Usage Benchmark Suite

Automated benchmark comparing AI context/token usage **without `kg`** (reading raw source files) vs. **with `kg`** (`rusty graph query` / `kg` tools).

## Folder Structure

```text
benchmarks/kg_tokens/
├── README.md           # This guide
├── tasks.json          # Benchmark tasks and expected ground-truth terms
├── run_benchmark.py    # Zero-dependency Python benchmark runner
└── results/            # Generated JSON and Markdown reports
```

## Prerequisites

1. Build `kg` and index the repository:
   ```bash
   cargo build -p kg --bin kg
   ./target/debug/kg index
   ```

## Usage

### 1. Offline Context-Size Benchmark (No API Key Required)
Measures the exact token footprint (`~chars/4`) of raw baseline files vs. `rusty graph query ... --format compact`:
```bash
python benchmarks/kg_tokens/run_benchmark.py --mode offline
```

### 2. End-to-End LLM Agent Benchmark
Runs a real multi-turn tool-calling loop with identical prompts in both modes (`no_kg` vs. `with_kg`):

- **Gemini:**
  ```bash
  export GEMINI_API_KEY="..."
  python benchmarks/kg_tokens/run_benchmark.py --mode gemini --model gemini-2.5-flash
  ```
- **OpenAI:**
  ```bash
  export OPENAI_API_KEY="..."
  python benchmarks/kg_tokens/run_benchmark.py --mode openai --model gpt-4o-mini
  ```

Reports are written to `benchmarks/kg_tokens/results/latest_<mode>.md` and `.json`.
