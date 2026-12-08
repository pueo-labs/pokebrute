# Delete a native build tree whose CMake cache was generated for a different
# source or binary directory. CMake refuses to configure that tree, and a
# restored cache must not decide the result.
cmake_minimum_required(VERSION 3.24)

function(pokebrute_compare_key path out_var)
    if("${path}" STREQUAL "")
        set(${out_var} "" PARENT_SCOPE)
        return()
    endif()
    file(TO_CMAKE_PATH "${path}" path)
    if(NOT IS_ABSOLUTE "${path}")
        cmake_path(ABSOLUTE_PATH path BASE_DIRECTORY "${CMAKE_CURRENT_SOURCE_DIR}" NORMALIZE OUTPUT_VARIABLE path)
    else()
        cmake_path(NORMAL_PATH path OUTPUT_VARIABLE path)
    endif()
    if(CMAKE_HOST_WIN32)
        string(TOLOWER "${path}" path)
    endif()
    set(${out_var} "${path}" PARENT_SCOPE)
endfunction()

function(pokebrute_reset_foreign_build source_dir binary_dir removed_var)
    set(${removed_var} FALSE PARENT_SCOPE)
    if("${binary_dir}" STREQUAL "")
        message(FATAL_ERROR "BINARY_DIR is required")
    endif()
    file(TO_CMAKE_PATH "${binary_dir}" binary_dir)
    if(NOT IS_ABSOLUTE "${binary_dir}")
        cmake_path(ABSOLUTE_PATH binary_dir BASE_DIRECTORY "${CMAKE_CURRENT_SOURCE_DIR}" NORMALIZE OUTPUT_VARIABLE binary_abs)
    else()
        cmake_path(NORMAL_PATH binary_dir OUTPUT_VARIABLE binary_abs)
    endif()
    set(cache "${binary_abs}/CMakeCache.txt")
    if(NOT EXISTS "${cache}")
        return()
    endif()

    file(STRINGS "${cache}" cache_lines)
    set(recorded_binary "")
    set(recorded_source "")
    foreach(line IN LISTS cache_lines)
        if(line MATCHES "^CMAKE_CACHEFILE_DIR:INTERNAL=(.*)$")
            set(recorded_binary "${CMAKE_MATCH_1}")
        elseif(line MATCHES "^CMAKE_HOME_DIRECTORY:INTERNAL=(.*)$")
            set(recorded_source "${CMAKE_MATCH_1}")
        endif()
    endforeach()

    set(mismatch TRUE)
    if(NOT recorded_binary STREQUAL "" AND NOT recorded_source STREQUAL "")
        pokebrute_compare_key("${source_dir}" expected_source)
        pokebrute_compare_key("${binary_abs}" expected_binary)
        pokebrute_compare_key("${recorded_source}" recorded_source_key)
        pokebrute_compare_key("${recorded_binary}" recorded_binary_key)
        if(recorded_binary_key STREQUAL expected_binary AND recorded_source_key STREQUAL expected_source)
            set(mismatch FALSE)
        endif()
    endif()
    if(NOT mismatch)
        return()
    endif()

    message(STATUS "Removing native build tree recorded for a different work directory")
    file(REMOVE_RECURSE "${binary_abs}")
    set(${removed_var} TRUE PARENT_SCOPE)
endfunction()

function(pokebrute_reset_self_test)
    string(RANDOM LENGTH 8 ALPHABET "0123456789abcdef" suffix)
    if(DEFINED ENV{RUNNER_TEMP} AND NOT "$ENV{RUNNER_TEMP}" STREQUAL "")
        set(tmp_root "$ENV{RUNNER_TEMP}")
    elseif(DEFINED ENV{TMPDIR} AND NOT "$ENV{TMPDIR}" STREQUAL "")
        set(tmp_root "$ENV{TMPDIR}")
    elseif(DEFINED ENV{TEMP} AND NOT "$ENV{TEMP}" STREQUAL "")
        set(tmp_root "$ENV{TEMP}")
    else()
        set(tmp_root "/tmp")
    endif()
    set(root "${tmp_root}/pokebrute-native-cache-${suffix}")
    file(MAKE_DIRECTORY "${root}/native")
    file(WRITE "${root}/native/CMakeLists.txt" "cmake_minimum_required(VERSION 3.24)\nproject(cacheprobe LANGUAGES NONE)\n")

    execute_process(
        COMMAND "${CMAKE_COMMAND}" -S "${root}/native" -B "${root}/build"
        RESULT_VARIABLE configure_status
        OUTPUT_VARIABLE configure_output
        ERROR_VARIABLE configure_output)
    if(NOT configure_status EQUAL 0)
        file(REMOVE_RECURSE "${root}")
        message(FATAL_ERROR "native build tree reset test could not create a cache: ${configure_output}")
    endif()
    file(WRITE "${root}/build/keep.txt" "keep\n")

    pokebrute_reset_foreign_build("${root}/native" "${root}/build" removed)
    if(removed OR NOT EXISTS "${root}/build/keep.txt")
        file(REMOVE_RECURSE "${root}")
        message(FATAL_ERROR "native build tree reset test removed a matching tree")
    endif()

    # A relative path from the tree's parent must resolve to the same cache.
    execute_process(
        COMMAND "${CMAKE_COMMAND}" -DSOURCE_DIR=native -DBINARY_DIR=build -P "${CMAKE_CURRENT_LIST_FILE}"
        WORKING_DIRECTORY "${root}"
        RESULT_VARIABLE relative_status
        OUTPUT_VARIABLE relative_output
        ERROR_VARIABLE relative_output)
    if(NOT relative_status EQUAL 0 OR NOT EXISTS "${root}/build/keep.txt")
        file(REMOVE_RECURSE "${root}")
        message(FATAL_ERROR "native build tree reset test rejected a relative matching path: ${relative_output}")
    endif()

    file(READ "${root}/build/CMakeCache.txt" cache_text)
    string(REGEX REPLACE "CMAKE_CACHEFILE_DIR:INTERNAL=[^\n]*" "CMAKE_CACHEFILE_DIR:INTERNAL=${root}/build/../build" cache_text "${cache_text}")
    string(REGEX REPLACE "CMAKE_HOME_DIRECTORY:INTERNAL=[^\n]*" "CMAKE_HOME_DIRECTORY:INTERNAL=${root}/native/../native" cache_text "${cache_text}")
    file(WRITE "${root}/build/CMakeCache.txt" "${cache_text}")
    pokebrute_reset_foreign_build("${root}/native" "${root}/build" removed)
    if(removed OR NOT EXISTS "${root}/build/keep.txt")
        file(REMOVE_RECURSE "${root}")
        message(FATAL_ERROR "native build tree reset test removed an equivalent path")
    endif()

    file(WRITE "${root}/build/CMakeCache.txt"
        "CMAKE_CACHEFILE_DIR:INTERNAL=${root}/elsewhere/build\n"
        "CMAKE_HOME_DIRECTORY:INTERNAL=${root}/elsewhere/native\n")
    execute_process(
        COMMAND "${CMAKE_COMMAND}" -DSOURCE_DIR=native -DBINARY_DIR=build -P "${CMAKE_CURRENT_LIST_FILE}"
        WORKING_DIRECTORY "${root}"
        RESULT_VARIABLE relative_status
        OUTPUT_VARIABLE relative_output
        ERROR_VARIABLE relative_output)
    if(NOT relative_status EQUAL 0 OR EXISTS "${root}/build")
        file(REMOVE_RECURSE "${root}")
        message(FATAL_ERROR "native build tree reset test kept a relative tree from another directory: ${relative_output}")
    endif()

    file(MAKE_DIRECTORY "${root}/build")
    file(WRITE "${root}/build/CMakeCache.txt"
        "CMAKE_CACHEFILE_DIR:INTERNAL=${root}/elsewhere/build\n"
        "CMAKE_HOME_DIRECTORY:INTERNAL=${root}/elsewhere/native\n")
    pokebrute_reset_foreign_build("${root}/native" "${root}/build" removed)
    if(NOT removed OR EXISTS "${root}/build")
        file(REMOVE_RECURSE "${root}")
        message(FATAL_ERROR "native build tree reset test kept a tree from another directory")
    endif()

    file(MAKE_DIRECTORY "${root}/build")
    file(WRITE "${root}/build/CMakeCache.txt" "CMAKE_CACHEFILE_DIR:INTERNAL=${root}/build\n")
    file(WRITE "${root}/build/keep.txt" "keep\n")
    pokebrute_reset_foreign_build("${root}/native" "${root}/build" removed)
    if(NOT removed OR EXISTS "${root}/build")
        file(REMOVE_RECURSE "${root}")
        message(FATAL_ERROR "native build tree reset test kept a cache with no source directory")
    endif()

    file(REMOVE_RECURSE "${root}")
    message(STATUS "Native build tree reset checks passed")
endfunction()

if(SELF_TEST)
    pokebrute_reset_self_test()
    return()
endif()

if(NOT DEFINED SOURCE_DIR OR NOT DEFINED BINARY_DIR)
    message(FATAL_ERROR "SOURCE_DIR and BINARY_DIR are required")
endif()
pokebrute_reset_foreign_build("${SOURCE_DIR}" "${BINARY_DIR}" _removed)
