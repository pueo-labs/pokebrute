cmake_minimum_required(VERSION 3.24)
project(pokebrute_runtime LANGUAGES C CXX)
set(CMAKE_POSITION_INDEPENDENT_CODE ON)
# mGBA 0.10.5 declares an older minimum; this keeps CMake 4 compatible.
set(CMAKE_POLICY_VERSION_MINIMUM 3.5)
set(MGBA_SOURCE_DIR "" CACHE PATH "Existing checkout of the pinned mGBA commit")
if(NOT MGBA_SOURCE_DIR)
    include(FetchContent)
    FetchContent_Declare(mgba_source
        GIT_REPOSITORY https://github.com/mgba-emu/mgba.git
        GIT_TAG 26b7884bc25a5933960f3cdcd98bac1ae14d42e2
        # Populate first; configure the verified tree below with our GB-only options.
        SOURCE_SUBDIR pokebrute-download-only)
    FetchContent_MakeAvailable(mgba_source)
    set(MGBA_SOURCE_DIR "${mgba_source_SOURCE_DIR}")
endif()
find_package(Git REQUIRED)
execute_process(COMMAND "${GIT_EXECUTABLE}" -C "${MGBA_SOURCE_DIR}" rev-parse HEAD
    OUTPUT_VARIABLE MGBA_REVISION OUTPUT_STRIP_TRAILING_WHITESPACE COMMAND_ERROR_IS_FATAL ANY)
if(NOT MGBA_REVISION STREQUAL "26b7884bc25a5933960f3cdcd98bac1ae14d42e2")
    message(FATAL_ERROR "mGBA checkout must match the pinned 0.10.5 commit")
endif()
execute_process(COMMAND "${GIT_EXECUTABLE}" -C "${MGBA_SOURCE_DIR}" status --porcelain --untracked-files=all
    OUTPUT_VARIABLE MGBA_CHANGES OUTPUT_STRIP_TRAILING_WHITESPACE COMMAND_ERROR_IS_FATAL ANY)
if(MGBA_CHANGES)
    message(FATAL_ERROR "mGBA source must be clean; record and review upstream patches explicitly")
endif()
set(LIBMGBA_ONLY ON)
set(M_CORE_GB ON)
set(M_CORE_GBA OFF)
set(ENABLE_SCRIPTING OFF)
set(BUILD_LTO OFF)
add_subdirectory("${MGBA_SOURCE_DIR}" mgba EXCLUDE_FROM_ALL)
add_library(pokebrute_runtime SHARED bridge.c)
target_link_libraries(pokebrute_runtime PRIVATE mgba)
target_compile_definitions(pokebrute_runtime PRIVATE BUILD_STATIC)
set_target_properties(pokebrute_runtime PROPERTIES C_STANDARD 11)
# Checkpoints record the exact verified engine revision they came from.
target_compile_definitions(pokebrute_runtime PRIVATE PB_ENGINE_REVISION="${MGBA_REVISION}")
