/*
 * Reference 50 Hz (20 ms period) Sensor Sampling & JSON Telemetry Workload
 * for ESP-IDF (FreeRTOS) on ESP32-C3 (fair same-board baseline against Moly OS `.mapp`).
 *
 * Workload matches `benchmarks/compare_esp32c3/moly-50hz-node/src/lib.rs` 1:1:
 *   - 100 samples at 50 Hz (20,000 us period, 2.0 s total) using `vTaskDelayUntil`
 *   - Reads GPIO3 ADC1_CHANNEL_3 (`adc_oneshot_read`)
 *   - Emits JSON telemetry every 50 samples (1 Hz)
 *   - Reports exact `esp_timer_get_time()` microsecond period jitter & free heap
 *
 * Note on 1-line edit redeploy:
 *   ESP-IDF compiles monolithic C firmware (`idf.py build flash`), requiring full
 *   chip reboot (100% OS downtime) to change a single constant, and a null-deref
 *   or divide-by-zero inside a FreeRTOS task triggers a chip-wide Guru Meditation
 *   panic/reboot unless guarded externally.
 */

#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#include "esp_adc/adc_oneshot.h"
#include "esp_heap_caps.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

#define PERIOD_MS 20
#define PERIOD_US 20000LL
#define SAMPLES   100

static void bench_50hz_task(void *arg) {
    (void)arg;
    adc_oneshot_unit_handle_t adc1 = NULL;
    adc_oneshot_unit_init_cfg_t unit_cfg = {.unit_id = ADC_UNIT_1};
    ESP_ERROR_CHECK(adc_oneshot_new_unit(&unit_cfg, &adc1));

    adc_oneshot_chan_cfg_t chan_cfg = {
        .atten = ADC_ATTEN_DB_12,
        .bitwidth = ADC_BITWIDTH_DEFAULT,
    };
    ESP_ERROR_CHECK(adc_oneshot_config_channel(adc1, ADC_CHANNEL_3, &chan_cfg));

    size_t free_ram = heap_caps_get_free_size(MALLOC_CAP_DEFAULT);
    TickType_t last_wake = xTaskGetTickCount();
    int64_t prev_us = esp_timer_get_time();
    int64_t min_dt = INT64_MAX, max_dt = 0, max_jitter = 0, sum_jitter = 0;
    int64_t sum_mv = 0;

    for (int i = 0; i < SAMPLES; i++) {
        vTaskDelayUntil(&last_wake, pdMS_TO_TICKS(PERIOD_MS));
        int64_t now_us = esp_timer_get_time();
        int64_t dt = now_us - prev_us;
        prev_us = now_us;

        if (dt < min_dt) min_dt = dt;
        if (dt > max_dt) max_dt = dt;
        int64_t jit = llabs(dt - PERIOD_US);
        if (jit > max_jitter) max_jitter = jit;
        sum_jitter += jit;

        int raw = 0;
        adc_oneshot_read(adc1, ADC_CHANNEL_3, &raw);
        sum_mv += (raw * 3100) / 4095;

        if ((i + 1) % 50 == 0) {
            int64_t avg_mv = sum_mv / (i + 1);
            printf("{\"ts_us\":%" PRId64 ",\"topic\":\"bench_50hz\",\"avg_mv\":%" PRId64 "}\n",
                   now_us, avg_mv);
        }
    }

    printf("[espidf-50hz] n=%d | min_dt=%" PRId64 "us max_dt=%" PRId64
           "us | mean_jitter=%" PRId64 "us max_jitter=%" PRId64
           "us | avg_mv=%" PRId64 " | free_ram=%uB\n",
           SAMPLES, min_dt, max_dt, sum_jitter / SAMPLES, max_jitter,
           sum_mv / SAMPLES, (unsigned)free_ram);

    adc_oneshot_del_unit(adc1);
    vTaskDelete(NULL);
}

void app_main(void) {
    xTaskCreate(bench_50hz_task, "bench_50hz", 4096, NULL, 5, NULL);
}
