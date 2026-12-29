#!/usr/bin/env bash
set -euo pipefail

# Load Rust toolchain & local tools (espflash + Espressif QEMU)
if [ -f "$HOME/.cargo/env" ]; then
  # shellcheck disable=SC1090
  source "$HOME/.cargo/env"
fi
export PATH="$HOME/.local/bin:$HOME/opt/esp-qemu/qemu/bin:$PATH"

PROFILE="release"
CARGO_FLAGS=(--release)
BUILD_ONLY=false
TCP_PORT=""
UART1_PORT=""
BOARD="esp32c3"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --board)
      BOARD="${2:-esp32c3}"
      shift 2
      ;;
    --debug)
      PROFILE="debug"
      CARGO_FLAGS=()
      shift
      ;;
    --build-only)
      BUILD_ONLY=true
      shift
      ;;
    --tcp)
      if [[ $# -ge 2 && "$2" =~ ^[0-9]+$ ]]; then
        TCP_PORT="$2"
        shift 2
      else
        TCP_PORT="4320"
        shift
      fi
      ;;
    --uart1)
      if [[ $# -ge 2 && "$2" =~ ^[0-9]+$ ]]; then
        UART1_PORT="$2"
        shift 2
      else
        UART1_PORT="4321"
        shift
      fi
      ;;
    *)
      echo "Usage: bash run.sh [--debug] [--build-only] [--tcp [port]] [--uart1 [port]]"
      exit 1
      ;;
  esac
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/moly-os-target}"
OUT_DIR="$HOME/.cache/moly-os-esp32c3"
BUILD_DIR="${SCRIPT_DIR}/build"
mkdir -p "$OUT_DIR" "$BUILD_DIR"

if [ "$BOARD" != "esp32c3" ]; then
  case "$BOARD" in
    qemu-virt)
      echo "[build] Compiling Moly OS (QEMU RISC-V 32 virt / riscv32imc, ${PROFILE})..."
      cargo build -p moly-board-qemu-virt "${CARGO_FLAGS[@]}"
      ELF="${CARGO_TARGET_DIR}/riscv32imc-unknown-none-elf/${PROFILE}/moly-qemu-virt"
      QEMU_BIN="/usr/bin/qemu-system-riscv32"
      QEMU_BASE=(-machine virt -bios none -kernel "$ELF")
      ;;
    mps2-an385)
      echo "[build] Compiling Moly OS (ARM Cortex-M3 MPS2-AN385 / thumbv7m, ${PROFILE})..."
      cargo build --target thumbv7m-none-eabi -p moly-board-mps2-an385 "${CARGO_FLAGS[@]}"
      ELF="${CARGO_TARGET_DIR}/thumbv7m-none-eabi/${PROFILE}/moly-mps2-an385"
      QEMU_BIN="/usr/bin/qemu-system-arm"
      QEMU_BASE=(-machine mps2-an385 -kernel "$ELF")
      ;;
    sifive-u)
      echo "[build] Compiling Moly OS (64-bit SiFive FU540 / riscv64imac, ${PROFILE})..."
      cargo build --target riscv64imac-unknown-none-elf -p moly-board-sifive-u "${CARGO_FLAGS[@]}"
      ELF="${CARGO_TARGET_DIR}/riscv64imac-unknown-none-elf/${PROFILE}/moly-sifive-u"
      QEMU_BIN="/usr/bin/qemu-system-riscv64"
      QEMU_BASE=(-machine sifive_u -bios none -kernel "$ELF")
      ;;
    *)
      echo "Unknown board: $BOARD (expected: esp32c3 | qemu-virt | mps2-an385 | sifive-u)"
      exit 1
      ;;
  esac
  if [ "$BUILD_ONLY" = true ]; then
    exit 0
  fi
  if [ -n "$TCP_PORT" ]; then
    QEMU_EXTRA=(-display none -monitor none -serial "tcp:0.0.0.0:${TCP_PORT},server=on,wait=on")
    if [ -n "$UART1_PORT" ]; then
      QEMU_EXTRA+=(-serial "tcp:0.0.0.0:${UART1_PORT},server=on,wait=off")
    fi
    echo "[run]   Booting Moly OS ($BOARD) on QEMU TCP 127.0.0.1:${TCP_PORT}..."
    exec "$QEMU_BIN" "${QEMU_BASE[@]}" "${QEMU_EXTRA[@]}"
  else
    echo "[run]   Booting Moly OS ($BOARD) on QEMU..."
    exec "$QEMU_BIN" "${QEMU_BASE[@]}" -nographic
  fi
fi

echo "[build] Compiling Moly OS (ESP32-C3 / riscv32imc, ${PROFILE})..."
cargo build -p moly-board-esp32c3 "${CARGO_FLAGS[@]}"

ELF="${CARGO_TARGET_DIR}/riscv32imc-unknown-none-elf/${PROFILE}/moly-esp32c3"
FLASH_IMG="${OUT_DIR}/moly-esp32c3-flash.bin"
APP_IMG="${OUT_DIR}/moly-esp32c3-app.bin"
PART_CSV="${SCRIPT_DIR}/boards/esp32c3/partitions.csv"

echo "[image] Packaging dual-slot A/B 4MB ESP32-C3 Flash image + raw OTA app via espflash..."
espflash save-image --chip esp32c3 --flash-size 4mb --partition-table "$PART_CSV" --merge "$ELF" "$FLASH_IMG"
espflash save-image --chip esp32c3 "$ELF" "$APP_IMG"

# Export artifacts into ./build/ for Wokwi web/VSCode simulation, real-board flashing & wireless OTA
cp "$ELF" "${BUILD_DIR}/moly-esp32c3.elf"
cp "$FLASH_IMG" "${BUILD_DIR}/moly-esp32c3-flash.bin"
cp "$APP_IMG" "${BUILD_DIR}/moly-esp32c3-app.bin"
echo "[export] Saved ${BUILD_DIR}/moly-esp32c3.elf, moly-esp32c3-flash.bin, and moly-esp32c3-app.bin"

if [ "$BUILD_ONLY" = true ]; then
  exit 0
fi

QEMU_ARGS=(
  -nographic
  -machine esp32c3
  -drive "file=${FLASH_IMG},if=mtd,format=raw"
)

if [ -n "$TCP_PORT" ]; then
  QEMU_ARGS+=(-serial "tcp:0.0.0.0:${TCP_PORT},server=on,wait=on")
  echo "[tcp]   Exposed ESP32-C3 UART0 console on TCP 127.0.0.1:${TCP_PORT} (waiting for client)"
  echo "        Connect via Moly Studio (QEMU TCP mode) or nc 127.0.0.1 ${TCP_PORT}"
else
  QEMU_ARGS+=(-serial mon:stdio)
fi

if [ -n "$UART1_PORT" ]; then
  QEMU_ARGS+=(-serial "tcp:0.0.0.0:${UART1_PORT},server=on,wait=off")
  echo "[uart1] Exposed ESP32-C3 UART1 on TCP 127.0.0.1:${UART1_PORT}"
  echo "        Connect a second terminal with: nc 127.0.0.1 ${UART1_PORT}"
fi

echo "[run]   Booting Moly OS on Espressif QEMU (ESP32-C3)..."
echo "        (Press Ctrl-A then X to exit QEMU)"
echo ""

exec qemu-system-riscv32 "${QEMU_ARGS[@]}"
