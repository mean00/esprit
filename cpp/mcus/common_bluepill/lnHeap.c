#include <stdint.h>
#include "FreeRTOS.h"

__attribute__((section(".initial_heap"), used)) uint8_t ucHeap[configTOTAL_HEAP_SIZE];
