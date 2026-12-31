.PHONY: check quick

# Full gate, run by CI.
check: media-tools quick
	cargo build --locked

.PHONY: media-tools
media-tools:
	@for tool in pdftoppm ffmpeg ffprobe; do \
		command -v "$$tool" >/dev/null || { echo "Missing $$tool for preview tests" >&2; exit 1; }; \
	done

# Everything but the final build, for iterating.
quick:
	scripts/check-structure.sh
	scripts/check-property-sync.sh
	scripts/check-updates.sh
	cargo fmt --check
	cargo clippy --locked --all-targets -- -D warnings
	cargo test --locked

# Local install. Defaults to the current user; nothing here touches system
# paths or default applications. PROFILE=dev reuses the debug build.
PREFIX ?= $(HOME)/.local
DESTDIR ?=
PROFILE ?= release
TARGET_DIR := $(or $(CARGO_TARGET_DIR),$(CARGO_BUILD_TARGET_DIR),target)
BUILD_DIR := $(TARGET_DIR)/$(if $(CARGO_BUILD_TARGET),$(CARGO_BUILD_TARGET)/)$(if $(filter dev,$(PROFILE)),debug,$(PROFILE))
BINDIR := $(DESTDIR)$(PREFIX)/bin
APPDIR := $(DESTDIR)$(PREFIX)/share/applications
ICONDIR := $(DESTDIR)$(PREFIX)/share/icons/hicolor

.PHONY: build install uninstall
build:
	cargo build --locked --profile $(PROFILE) --target-dir "$(TARGET_DIR)"

install: build
	install -Dm644 packaging/lark.desktop "$(APPDIR)/lark.desktop"
	sed -i 's|^Exec=.*|Exec="$(PREFIX)/bin/lark" %f|' "$(APPDIR)/lark.desktop"
	install -Dm644 packaging/icons/lark.svg "$(ICONDIR)/scalable/apps/lark.svg"
	install -Dm644 packaging/icons/lark-small.svg "$(ICONDIR)/16x16/apps/lark.svg"
	install -Dm644 packaging/icons/lark-small.svg "$(ICONDIR)/22x22/apps/lark.svg"
	@set -e; mkdir -p "$(BINDIR)"; \
	tmp=$$(mktemp "$(BINDIR)/.lark.XXXXXXXX"); \
	trap 'rm -f "$$tmp"' EXIT; trap 'exit 1' HUP INT TERM; \
	install -m755 "$(BUILD_DIR)/lark" "$$tmp"; \
	mv -fT "$$tmp" "$(BINDIR)/lark"

UPDATER := $(HOME)/.local/lib/lark
UNITS := $(or $(XDG_CONFIG_HOME),$(HOME)/.config)/systemd/user

.PHONY: install-auto install-managed
install-auto:
	systemctl --user show-environment >/dev/null
	$(MAKE) install-managed
	systemctl --user daemon-reload
	systemctl --user enable --now lark-update.timer

# Called by the initial install and by the timer. Never manage a staged package.
install-managed:
	@test "$(PREFIX)" = "$(HOME)/.local" && test -z "$(DESTDIR)" && test "$(PROFILE)" = release || \
		{ echo "Updates require the default per-user release install" >&2; exit 1; }
	git rev-parse --verify HEAD
	$(MAKE) install
	install -Dm755 scripts/lark-update "$(UPDATER)/update"
	install -Dm644 -t "$(UNITS)" packaging/lark-update.service packaging/lark-update.timer
	git rev-parse HEAD > "$(UPDATER)/revision.new"
	mv -fT "$(UPDATER)/revision.new" "$(UPDATER)/revision"

uninstall:
ifeq ($(DESTDIR)$(PREFIX),$(HOME)/.local)
	@if test -d "$(UPDATER)" || test -f "$(UNITS)/lark-update.timer" || test -f "$(UNITS)/lark-update.service"; then \
		systemctl --user disable --now lark-update.timer || true; \
		systemctl --user stop lark-update.service || true; \
		rm -f "$(UNITS)/timers.target.wants/lark-update.timer" \
		      "$(UNITS)/lark-update.service" "$(UNITS)/lark-update.timer" \
		      "$(UPDATER)/update" "$(UPDATER)/revision" "$(UPDATER)/revision.new" || exit 1; \
		rmdir "$(UPDATER)" 2>/dev/null || true; \
		systemctl --user daemon-reload || true; \
	fi
endif
	rm -f "$(BINDIR)/lark" "$(APPDIR)/lark.desktop" "$(ICONDIR)"/*/apps/lark.svg
