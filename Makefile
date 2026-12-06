.DEFAULT_GOAL := help

CARGO := cargo
API_BIN := robi-api
OPENAPI_SPEC := openapi/openapi.json

.PHONY: help
help:
	@echo "Common commands:"
	@echo "  make api           - run the local API"
	@echo "  make dev-api       - run the local API and restart it on Rust changes"
	@echo "  make lint          - check Rust and frontend formatting and lints"
	@echo "  make lint-restore  - same checks against --all-features (restore path)"
	@echo "  make fix           - format and apply lint fixes"
	@echo "  make test          - run the Rust workspace tests"
	@echo "  make test-restore  - run them against --all-features (restore path)"
	@echo "  make openapi-spec  - write $(OPENAPI_SPEC)"
	@echo "  make docs          - build the mdBook documentation"
	@echo "  make docs-serve    - serve the docs locally and open a browser"
	@echo "  make specs         - check the Quint state specs (needs quint)"

.PHONY: api
api:
	$(CARGO) run -p robi --bin $(API_BIN)

.PHONY: dev-api
dev-api:
	@command -v cargo-watch >/dev/null 2>&1 || ( \
		echo "cargo-watch is not installed. Install it with:"; \
		echo "  cargo install cargo-watch --locked"; \
		exit 1 \
	)
	cargo watch -w Cargo.toml -w Cargo.lock -w crates/robi -w crates/robi-core -x 'run -p robi --bin $(API_BIN)'

.PHONY: lint
lint:
	$(CARGO) fmt --all -- --check
	$(CARGO) clippy --workspace --all-targets -- -D warnings
	# The terminal front end is off by default, so `--all-features` alone would
	# only lint it on the restore path. Lint it here too.
	$(CARGO) clippy -p robi --features tui --all-targets -- -D warnings
	pnpm run lint
	scripts/check-doc-links.sh

.PHONY: fix
fix:
	$(CARGO) clippy --workspace --all-targets --fix --allow-dirty --allow-staged -- -D warnings
	$(CARGO) fmt --all
	pnpm run lint:fix

# The restore path: every feature in `crates/robi/Cargo.toml` turned on. This is
# where a missing feature-graph edge shows up, because the default build compiles
# no gated module at all.
.PHONY: lint-restore
lint-restore:
	$(CARGO) clippy --workspace --all-targets --all-features -- -D warnings

.PHONY: test
test:
	$(CARGO) test --workspace
	# The `tui` feature is off by default, so the workspace run above never
	# compiles it. Its tests are part of the default gate, not the restore path.
	$(CARGO) test -p robi --features tui

.PHONY: test-restore
test-restore:
	$(CARGO) test --workspace --all-features

.PHONY: openapi-spec
openapi-spec:
	mkdir -p $(dir $(OPENAPI_SPEC))
	$(CARGO) run -p robi --bin export-openapi > $(OPENAPI_SPEC)

.PHONY: docs
docs:
	mdbook build docs

.PHONY: docs-serve
docs-serve:
	mdbook serve docs --open

# The Quint state specs. See docs/src/reference/state-specs.md. Not run in CI:
# the runners do not install quint.
SPEC_SAMPLES := 20000

.PHONY: specs
specs:
	quint test specs/chat_runtime.qnt --main=current
	quint test specs/chat_runtime.qnt --main=unfixed
	quint test specs/chat_client.qnt --main=current
	quint test specs/chat_client.qnt --main=currentLikely
	quint test specs/chat_client.qnt --main=unfixed
	quint test specs/chat_client.qnt --main=unfixedLikely
	quint run specs/chat_runtime.qnt --main=current --invariant=allInvariants --max-samples=$(SPEC_SAMPLES) --max-steps=40 --verbosity=1
	quint run specs/chat_client.qnt --main=current --invariant=worstHolds --max-samples=$(SPEC_SAMPLES) --max-steps=40 --verbosity=1
	quint run specs/chat_client.qnt --main=currentLikely --invariant=allInvariants --max-samples=$(SPEC_SAMPLES) --max-steps=40 --verbosity=1
