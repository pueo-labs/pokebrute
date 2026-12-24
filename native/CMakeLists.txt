cmake_minimum_required(VERSION 3.24)
project(pokebrute_runtime LANGUAGES C CXX)
set(CMAKE_POSITION_INDEPENDENT_CODE ON)
# mGBA 0.11.0 declares an older minimum; this keeps CMake 4 compatible.
set(CMAKE_POLICY_VERSION_MINIMUM 3.5)
set(MGBA_PIN "d93e4449b8b2ed334e70bd1eb629d3a4484851cb")
set(MGBA_SOURCE_DIR "" CACHE PATH "Existing checkout of the pinned mGBA commit")
find_package(Git REQUIRED)

# A directory is usable only when it is exactly the pinned commit and has no local changes.
function(pokebrute_mgba_checkout_ok dir result_var)
    set(${result_var} FALSE PARENT_SCOPE)
    if(NOT IS_DIRECTORY "${dir}/.git")
        return()
    endif()
    execute_process(
        COMMAND "${GIT_EXECUTABLE}" -C "${dir}" rev-parse HEAD
        OUTPUT_VARIABLE rev
        OUTPUT_STRIP_TRAILING_WHITESPACE
        RESULT_VARIABLE rev_status
        ERROR_QUIET)
    execute_process(
        COMMAND "${GIT_EXECUTABLE}" -C "${dir}" status --porcelain --untracked-files=all
        OUTPUT_VARIABLE dirty
        OUTPUT_STRIP_TRAILING_WHITESPACE
        RESULT_VARIABLE dirty_status
        ERROR_QUIET)
    if(rev_status EQUAL 0 AND dirty_status EQUAL 0 AND rev STREQUAL "${MGBA_PIN}" AND dirty STREQUAL "")
        set(${result_var} TRUE PARENT_SCOPE)
    endif()
endfunction()

# FetchContent's git clone runs as an MSBuild custom command with the Visual
# Studio generator. MSBuild fails that command when git prints an error line,
# including after CMake's own retry has recovered. Fetch in this configure
# process instead, and retry a dropped connection before failing.
if(NOT MGBA_SOURCE_DIR)
    set(MGBA_SOURCE_DIR "${CMAKE_BINARY_DIR}/_deps/mgba-src")
    pokebrute_mgba_checkout_ok("${MGBA_SOURCE_DIR}" mgba_ready)
    if(NOT mgba_ready)
        set(ENV{GIT_TERMINAL_PROMPT} "0")
        set(mgba_attempt 0)
        while(NOT mgba_ready AND mgba_attempt LESS 5)
            math(EXPR mgba_attempt "${mgba_attempt} + 1")
            message(STATUS "Fetching pinned mGBA commit (attempt ${mgba_attempt} of 5)")
            file(REMOVE_RECURSE "${MGBA_SOURCE_DIR}")
            set(mgba_init_status 1)
            set(mgba_remote_status 1)
            set(mgba_config_status 1)
            set(mgba_fetch_status 1)
            set(mgba_checkout_status 1)
            execute_process(
                COMMAND "${GIT_EXECUTABLE}" -c init.defaultBranch=main init -q -b main "${MGBA_SOURCE_DIR}"
                RESULT_VARIABLE mgba_init_status
                ERROR_QUIET)
            if(mgba_init_status EQUAL 0)
                execute_process(
                    COMMAND "${GIT_EXECUTABLE}" -C "${MGBA_SOURCE_DIR}" remote add origin https://github.com/mgba-emu/mgba.git
                    RESULT_VARIABLE mgba_remote_status
                    ERROR_QUIET)
            endif()
            if(mgba_init_status EQUAL 0 AND mgba_remote_status EQUAL 0)
                # Ignore the machine line-ending setting so the cleanliness check stays stable.
                execute_process(
                    COMMAND "${GIT_EXECUTABLE}" -C "${MGBA_SOURCE_DIR}" config core.autocrlf false
                    RESULT_VARIABLE mgba_config_status
                    ERROR_QUIET)
            endif()
            if(mgba_init_status EQUAL 0 AND mgba_remote_status EQUAL 0 AND mgba_config_status EQUAL 0)
                execute_process(
                    COMMAND "${GIT_EXECUTABLE}"
                        -c http.version=HTTP/1.1
                        -c http.lowSpeedLimit=1000
                        -c http.lowSpeedTime=30
                        -C "${MGBA_SOURCE_DIR}"
                        fetch --depth 1 origin "${MGBA_PIN}"
                    RESULT_VARIABLE mgba_fetch_status)
            endif()
            if(mgba_init_status EQUAL 0 AND mgba_remote_status EQUAL 0 AND mgba_config_status EQUAL 0 AND mgba_fetch_status EQUAL 0)
                execute_process(
                    COMMAND "${GIT_EXECUTABLE}" -C "${MGBA_SOURCE_DIR}" checkout --detach FETCH_HEAD
                    RESULT_VARIABLE mgba_checkout_status
                    ERROR_QUIET)
            endif()
            if(mgba_checkout_status EQUAL 0)
                pokebrute_mgba_checkout_ok("${MGBA_SOURCE_DIR}" mgba_ready)
            endif()
            if(NOT mgba_ready AND mgba_attempt LESS 5)
                message(STATUS "Pinned mGBA fetch failed; retrying")
                math(EXPR mgba_sleep "${mgba_attempt} * 5")
                execute_process(COMMAND "${CMAKE_COMMAND}" -E sleep "${mgba_sleep}")
            endif()
        endwhile()
        if(NOT mgba_ready)
            message(FATAL_ERROR "Could not fetch the pinned mGBA commit after ${mgba_attempt} attempts")
        endif()
    endif()
endif()
execute_process(COMMAND "${GIT_EXECUTABLE}" -C "${MGBA_SOURCE_DIR}" rev-parse HEAD
    OUTPUT_VARIABLE MGBA_REVISION OUTPUT_STRIP_TRAILING_WHITESPACE COMMAND_ERROR_IS_FATAL ANY)
if(NOT MGBA_REVISION STREQUAL "${MGBA_PIN}")
    message(FATAL_ERROR "mGBA checkout must match the pinned 0.11.0 commit")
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
# mGBA's public structs change shape with its build options (struct mCore has
# optional members). Compile the bridge with exactly the library's definitions,
# so a field is never read at the wrong offset.
get_target_property(MGBA_DEFINITIONS mgba COMPILE_DEFINITIONS)
if(NOT MGBA_DEFINITIONS)
    message(FATAL_ERROR "mGBA's compile definitions are not available to the bridge")
endif()
target_compile_definitions(pokebrute_runtime PRIVATE ${MGBA_DEFINITIONS})
set_target_properties(pokebrute_runtime PROPERTIES C_STANDARD 11)
# Checkpoints record the exact verified engine revision they came from.
target_compile_definitions(pokebrute_runtime PRIVATE PB_ENGINE_REVISION="${MGBA_REVISION}")
