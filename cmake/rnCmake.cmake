if(NOT Rust_CARGO_TARGET)
  if(LN_ARCH STREQUAL "RISCV")
    if(USE_HW_FPU)
      set(Rust_CARGO_TARGET
          "riscv32imafc-unknown-none-elf"
          CACHE INTERNAL "")
      # SET(Rust_CARGO_TARGET "${ESPRIT_ROOT}/mcus/riscv_ch32v3x/riscv32imacf-unknown-none-elf.json" CACHE INTERNAL "")
      # SET(LN_RUST_BUILD_FLAGS  -Z build-std=core,alloc CACHE INTERNAL "") MESSAGE(STATUS "Disabling rust-lto for
      # riscv32-imacf, expect big binaries") SET(LN_LTO_RUST_FLAGS "" CACHE INTERNAL "")
    else()
      set(Rust_CARGO_TARGET
          "riscv32imac-unknown-none-elf"
          CACHE INTERNAL "")
    endif()
  else()
    if(LN_ARCH STREQUAL "ARM")
      if("${LN_MCU}" STREQUAL "M4")
        # SET(Rust_CARGO_TARGET "${ESPRIT_ROOT}/arm_gd32fx/thumbv7em-none-eabihf.json" CACHE INTERNAL "")
        # SET(LN_RUST_BUILD_FLAGS  -Z build-std=core,alloc CACHE INTERNAL "")
        set(Rust_CARGO_TARGET
            "thumbv7em-none-eabihf"
            CACHE INTERNAL "")
      elseif("${LN_MCU}" STREQUAL "M3")
        # SET(Rust_CARGO_TARGET "${ESPRIT_ROOT}/arm_gd32fx/thumbv7m-none-eabi.json" CACHE INTERNAL "")
        # SET(LN_RUST_BUILD_FLAGS  -Z build-std=core,alloc CACHE INTERNAL "")
        set(Rust_CARGO_TARGET
            "thumbv7m-none-eabi"
            CACHE INTERNAL "")
      elseif("${LN_MCU}" STREQUAL "RP2040")
        # SET(Rust_CARGO_TARGET "${ESPRIT_ROOT}/arm_gd32fx/thumbv7m-none-eabi.json" CACHE INTERNAL "")
        # SET(LN_RUST_BUILD_FLAGS  -Z build-std=core,alloc CACHE INTERNAL "")
        set(Rust_CARGO_TARGET
            "thumbv6m-none-eabi"
            CACHE INTERNAL "")
      elseif("${LN_MCU}" STREQUAL "RP2350")
        set(Rust_CARGO_TARGET
            "thumbv8m.main-none-eabi"
            CACHE INTERNAL "")
      endif()
    else()
      set(Rust_CARGO_TARGET
          "x86_64-unknown-linux-gnu"
          CACHE INTERNAL "")
    endif()
  endif()

endif()
#
message(STATUS " Rust cargo target : ${Rust_CARGO_TARGET} (ARCH = ${LN_ARCH})")
#
add_subdirectory(${ESPRIT_ROOT}/rust/corrosion corrosion)
#
macro(RUST_ADD tgt MANIFEST)
  # MESSAGE(STATUS "${ARGC}:<${ARGN}>:<${LN_RUST_BUILD_FLAGS}>")
  set(CORROSION_RUSTFLAGS "-C no-default-libs")
  corrosion_import_crate(MANIFEST_PATH ${MANIFEST} FLAGS "${LN_RUST_BUILD_FLAGS}")
  corrosion_add_target_rustflags(${tgt} "${LN_LTO_RUST_FLAGS}")
  if(DEFINED LN_MCU_SPEED)
    corrosion_set_env_vars(${tgt} "LN_MCU_SPEED=${LN_MCU_SPEED}")
  endif()
  if(DEFINED LN_INITIAL_STACK_SIZE)
    corrosion_set_env_vars(${tgt} "LN_INITIAL_STACK_SIZE=${LN_INITIAL_STACK_SIZE}")
  endif()
  if(DEFINED LN_INITIAL_TASK_PRIORITY)
    corrosion_set_env_vars(${tgt} "LN_INITIAL_TASK_PRIORITY=${LN_INITIAL_TASK_PRIORITY}")
  endif()
  if(TARGET freertos_struct_header)
    corrosion_set_env_vars(${tgt} "LN_FREERTOS_GENERATED_RS=${CMAKE_BINARY_DIR}/freertos_generated.rs")
    if(TARGET _cargo-build_${tgt})
      add_dependencies(_cargo-build_${tgt} freertos_struct_header)
    endif()
  endif()
  if(${ARGC} GREATER 2)
    set(ARGN_LIST ${ARGN})
    string(REPLACE ";" " " SPACE_SEPARATED_STRING "${ARGN_LIST}")
    message(STATUS "   RUST : Enabling feature(s) <${ARGN}> => <${ARGN_LIST}>")
    corrosion_set_features(${tgt} NO_DEFAULT_FEATURES FEATURES ${ARGN_LIST})
  endif()
endmacro()
