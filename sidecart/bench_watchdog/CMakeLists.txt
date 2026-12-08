cmake_minimum_required(VERSION 3.13)
if(NOT PICO_SDK_PATH)
    set(PICO_SDK_PATH "$ENV{PICO_SDK_PATH}")
endif()
include("${PICO_SDK_PATH}/external/pico_sdk_import.cmake")
project(watchdog_bench C CXX ASM)
pico_sdk_init()
add_executable(watchdog_bench main.c ../runtime_health.c)
target_include_directories(watchdog_bench PRIVATE ..)
target_compile_definitions(watchdog_bench PRIVATE
    USBD_PRODUCT="Sidecart Watchdog"
    PICO_STDIO_USB_CONNECTION_WITHOUT_DTR=1
    PICO_STDIO_USB_ENABLE_RESET_VIA_BAUD_RATE=0)
target_link_libraries(watchdog_bench pico_stdlib hardware_watchdog pico_bootrom)
pico_enable_stdio_uart(watchdog_bench 0)
pico_enable_stdio_usb(watchdog_bench 1)
