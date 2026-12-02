#!/bin/sh
# Build what the app links into app/build/native: the wallet core for each
# ABI with its Kotlin bindings, and the chain module's AAR.
#
# Needs Rust with the aarch64-linux-android and x86_64-linux-android
# targets, the NDK at ANDROID_NDK_HOME, Go and gomobile. PROFILE=debug
# builds the core unoptimized. ABIS names the ABIs to build, of
# "arm64-v8a x86_64" (both by default): "x86_64" alone makes an app for
# the emulator only, in half the time.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
apps=$here/../..
out=$here/app/build/native
profile=${PROFILE:-release}
abis=${ABIS:-arm64-v8a x86_64}
: "${ANDROID_NDK_HOME:?the NDK}"
api=26
bin=$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin
target_dir=${CARGO_TARGET_DIR:-$apps/target}
flag=--release
[ "$profile" = release ] || flag=

# Built afresh: no ABI left from an earlier build of others.
rm -rf "$out/jniLibs"
mkdir -p "$out"
gomobile=
for abi in $abis; do
	case $abi in
	arm64-v8a) arch=aarch64 go=android/arm64 ;;
	x86_64) arch=x86_64 go=android/amd64 ;;
	*)
		echo "native.sh: no ABI $abi, of arm64-v8a and x86_64" >&2
		exit 1
		;;
	esac
	gomobile=${gomobile:+$gomobile,}$go
	triple=$arch-linux-android
	upper=$(echo "$arch" | tr a-z A-Z)
	export "CARGO_TARGET_${upper}_LINUX_ANDROID_LINKER=$bin/$triple$api-clang"
	export "CC_${arch}_linux_android=$bin/$triple$api-clang"
	export "CXX_${arch}_linux_android=$bin/$triple$api-clang++"
	export "AR_${arch}_linux_android=$bin/llvm-ar"
	export "RANLIB_${arch}_linux_android=$bin/llvm-ranlib"
	(cd "$apps" && cargo build --locked $flag -p licash-mobile --lib --target "$triple")
	mkdir -p "$out/jniLibs/$abi"
	cp "$target_dir/$triple/$profile/liblicash_mobile.so" "$out/jniLibs/$abi/"
done

# The bindings are the same whichever ABI's library they are read from.
first=${abis%% *}
rm -rf "$out/kotlin"
(cd "$apps" && cargo run --locked -p licash-mobile --features bindgen --bin uniffi-bindgen -- \
	generate --library "$out/jniLibs/$first/liblicash_mobile.so" \
	--language kotlin --no-format --out-dir "$out/kotlin")

# Bindings are made from the libraries' symbols: strip them only now.
if [ "$profile" = release ]; then
	"$bin/llvm-strip" --strip-unneeded "$out"/jniLibs/*/liblicash_mobile.so
fi

chain=$apps/mobile/chain
[ -d "$chain/upstream/neutrino" ] || "$chain/upstream/materialize.sh"
(cd "$chain" && gomobile bind -target "$gomobile" -androidapi $api \
	-javapkg org.licash.chain -o "$out/chain.aar" ./mobile)
rm -f "$out/chain-sources.jar"
