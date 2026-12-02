.PHONY: all build daemon test lint clean

all: build

build:
	./build.sh

daemon:
	BUILD_DAEMON_ONLY=1 ./build.sh

test:
	cargo test --manifest-path daemon/Cargo.toml
	sh tests/shell_test.sh
	node --test tests/webui.test.mjs

lint:
	shellcheck -s sh \
		module/lib/common.sh \
		module/customize.sh \
		module/service.sh \
		module/action.sh \
		module/uninstall.sh \
		module/control.sh \
		module/META-INF/com/google/android/update-binary \
		build.sh \
		tests/shell_test.sh

clean:
	cargo clean --manifest-path daemon/Cargo.toml
	rm -rf dist
