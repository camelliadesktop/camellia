// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

// Host test of the layer's memory-type rewrite (H0d §4.4), built and run by
// test_aemu_host_layer.py. It includes the layer itself, for its static
// functions.

#include "aemu_host_layer.c"

#define DL VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT
#define HV VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT
#define HC VK_MEMORY_PROPERTY_HOST_COHERENT_BIT
#define CACHED VK_MEMORY_PROPERTY_HOST_CACHED_BIT
#define PROTECTED VK_MEMORY_PROPERTY_PROTECTED_BIT

static int g_failures;

static void expect(const char* name, VkMemoryPropertyFlags got, VkMemoryPropertyFlags want) {
  if (got != want) {
    fprintf(stderr, "FAIL %s: got 0x%x, want 0x%x\n", name, got, want);
    g_failures++;
  }
}

static VkPhysicalDeviceMemoryProperties types(uint32_t count, const VkMemoryPropertyFlags* flags) {
  VkPhysicalDeviceMemoryProperties properties = {0};
  properties.memoryTypeCount = count;
  for (uint32_t i = 0; i < count; i++) {
    properties.memoryTypes[i].propertyFlags = flags[i];
  }
  return properties;
}

// Intel xe: device-local write-combined types lose host visibility; the
// cached coherent type keeps it.
static void test_intel_strips_write_combined(void) {
  const VkMemoryPropertyFlags flags[] = {DL, DL | HV | HC, HV | HC | CACHED};
  VkPhysicalDeviceMemoryProperties p = types(3, flags);
  rewrite_memory_properties(&p, NULL);
  expect("intel type 0", p.memoryTypes[0].propertyFlags, DL);
  expect("intel type 1", p.memoryTypes[1].propertyFlags, DL);
  expect("intel type 2", p.memoryTypes[2].propertyFlags, HV | HC | CACHED);
}

// A driver whose only coherent host-visible types are uncached keeps them:
// stripping would leave no host-visible coherent type.
static void test_no_cached_coherent_type_is_left_alone(void) {
  const VkMemoryPropertyFlags flags[] = {DL, HV | HC, DL | HV | HC, HV | CACHED};
  VkPhysicalDeviceMemoryProperties p = types(4, flags);
  rewrite_memory_properties(&p, NULL);
  for (uint32_t i = 0; i < 4; i++) {
    expect("uncached-only type", p.memoryTypes[i].propertyFlags, flags[i]);
  }
}

static void test_protected_is_always_stripped(void) {
  const VkMemoryPropertyFlags flags[] = {DL | PROTECTED, HV | HC};
  VkPhysicalDeviceMemoryProperties p = types(2, flags);
  rewrite_memory_properties(&p, NULL);
  expect("protected", p.memoryTypes[0].propertyFlags, DL);
  expect("uncached kept", p.memoryTypes[1].propertyFlags, HV | HC);
}

static void test_keep_wc_turns_the_rewrite_off(void) {
  setenv("CAMELLIA_LAYER_KEEP_WC", "1", 1);
  const VkMemoryPropertyFlags flags[] = {DL | HV | HC, HV | HC | CACHED};
  VkPhysicalDeviceMemoryProperties p = types(2, flags);
  rewrite_memory_properties(&p, NULL);
  expect("keep wc", p.memoryTypes[0].propertyFlags, DL | HV | HC);
  unsetenv("CAMELLIA_LAYER_KEEP_WC");
}

int main(void) {
  test_intel_strips_write_combined();
  test_no_cached_coherent_type_is_left_alone();
  test_protected_is_always_stripped();
  test_keep_wc_turns_the_rewrite_off();
  if (g_failures != 0) {
    fprintf(stderr, "%d failure(s)\n", g_failures);
    return 1;
  }
  printf("aemu_host_layer: memory rewrite OK\n");
  return 0;
}
