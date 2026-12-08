# Hash the Actions workspace for the native build cache key.
# The hash distinguishes work directories without recording the path.
cmake_minimum_required(VERSION 3.24)

if(NOT DEFINED ENV{GITHUB_WORKSPACE} OR "$ENV{GITHUB_WORKSPACE}" STREQUAL "")
    message(FATAL_ERROR "GITHUB_WORKSPACE is required")
endif()
if(NOT DEFINED ENV{GITHUB_OUTPUT} OR "$ENV{GITHUB_OUTPUT}" STREQUAL "")
    message(FATAL_ERROR "GITHUB_OUTPUT is required")
endif()

set(workspace "$ENV{GITHUB_WORKSPACE}")
file(TO_CMAKE_PATH "${workspace}" workspace)
cmake_path(NORMAL_PATH workspace)
if(CMAKE_HOST_WIN32)
    string(TOLOWER "${workspace}" workspace)
endif()
string(SHA256 workspace_hash "${workspace}")
string(LENGTH "${workspace_hash}" workspace_hash_length)
if(NOT workspace_hash_length EQUAL 64 OR NOT workspace_hash MATCHES "^[0-9a-f]+$")
    message(FATAL_ERROR "Work directory hash was not produced")
endif()
file(APPEND "$ENV{GITHUB_OUTPUT}" "id=${workspace_hash}\n")
