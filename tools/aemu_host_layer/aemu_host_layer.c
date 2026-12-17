// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

// VK_LAYER_CAMELLIA_aemu_host: a host-side Vulkan layer for FEMU/AEMU
// `--gpu host` (H0d, documentation/h0d_appliance_live_image.md §4.4, E1).
//
// It changes what the host driver reports to AEMU's gfxstream, and nothing
// else:
//
//  - Every memory type that is HOST_VISIBLE without HOST_CACHED loses
//    HOST_VISIBLE and HOST_COHERENT (it stays DEVICE_LOCAL). On Intel `xe`
//    such types are write-combined and not snooped; the guest maps
//    gfxstream's host-visible memory write-back through KVM, so writes can
//    stay in the CPU cache. Indices are unchanged, so no allocation needs
//    remapping. Only when a HOST_VISIBLE, HOST_COHERENT and HOST_CACHED type
//    remains: Vulkan requires a host-visible coherent type, and a driver
//    without a cached one (none seen) is left as it is, with a log line.
//    CAMELLIA_LAYER_KEEP_WC=1 turns this off (A/B test).
//  - protectedMemory is reported unsupported (features, queue families,
//    memory types): FEMU's sysmem has no secure heap and Scenic crash-loops
//    on a driver that offers it. CAMELLIA_LAYER_KEEP_PROTECTED=1 turns this
//    off.
//
// CAMELLIA_LAYER_LOG_FORMATS=1 adds a diagnostic and changes nothing: each
// distinct image-format and format-features query AEMU makes is logged once,
// with the host's answer, so a format the guest's goldfish driver reports as
// "not supported by device" can be named (H0d §9.3).
//
// Built and loaded by run_femu_gpu_host.sh, outside the Fuchsia build.

#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <vulkan/vk_layer.h>
#include <vulkan/vulkan.h>

#define LAYER_NAME "VK_LAYER_CAMELLIA_aemu_host"
#define LOG_PREFIX "[camellia-aemu-layer] "
#define MAX_INSTANCES 16
#define MAX_PHYSICAL_DEVICES 64
#define MAX_DEVICES 64

#define EXPORT __attribute__((visibility("default")))

typedef struct {
  VkInstance instance;
  PFN_vkGetInstanceProcAddr gipa;
  PFN_vkDestroyInstance destroy_instance;
  PFN_vkEnumeratePhysicalDevices enumerate_physical_devices;
  PFN_vkGetPhysicalDeviceMemoryProperties get_memory_properties;
  PFN_vkGetPhysicalDeviceMemoryProperties2 get_memory_properties2;
  PFN_vkGetPhysicalDeviceFeatures2 get_features2;
  PFN_vkGetPhysicalDeviceQueueFamilyProperties get_queue_family_properties;
  PFN_vkGetPhysicalDeviceQueueFamilyProperties2 get_queue_family_properties2;
  PFN_vkGetPhysicalDeviceImageFormatProperties get_image_format_properties;
  PFN_vkGetPhysicalDeviceImageFormatProperties2 get_image_format_properties2;
  PFN_vkGetPhysicalDeviceFormatProperties get_format_properties;
} InstanceData;

typedef struct {
  VkPhysicalDevice physical_device;
  InstanceData* instance;
  int logged;
} PhysicalDeviceData;

typedef struct {
  VkDevice device;
  PFN_vkGetDeviceProcAddr gdpa;
  PFN_vkDestroyDevice destroy_device;
} DeviceData;

static pthread_mutex_t g_lock = PTHREAD_MUTEX_INITIALIZER;
static InstanceData g_instances[MAX_INSTANCES];
static PhysicalDeviceData g_physical_devices[MAX_PHYSICAL_DEVICES];
static DeviceData g_devices[MAX_DEVICES];

static int env_flag(const char* name) {
  const char* value = getenv(name);
  return value != NULL && value[0] != '\0' && strcmp(value, "0") != 0;
}

static int keep_wc(void) { return env_flag("CAMELLIA_LAYER_KEEP_WC"); }
static int keep_protected(void) { return env_flag("CAMELLIA_LAYER_KEEP_PROTECTED"); }
static int log_formats(void) { return env_flag("CAMELLIA_LAYER_LOG_FORMATS"); }

// --- Lookup tables (callers hold g_lock) ------------------------------------

static InstanceData* find_instance(VkInstance instance) {
  for (int i = 0; i < MAX_INSTANCES; i++) {
    if (g_instances[i].instance == instance && instance != VK_NULL_HANDLE) {
      return &g_instances[i];
    }
  }
  return NULL;
}

static PhysicalDeviceData* find_physical_device(VkPhysicalDevice physical_device) {
  for (int i = 0; i < MAX_PHYSICAL_DEVICES; i++) {
    if (g_physical_devices[i].physical_device == physical_device &&
        physical_device != VK_NULL_HANDLE) {
      return &g_physical_devices[i];
    }
  }
  return NULL;
}

static DeviceData* find_device(VkDevice device) {
  for (int i = 0; i < MAX_DEVICES; i++) {
    if (g_devices[i].device == device && device != VK_NULL_HANDLE) {
      return &g_devices[i];
    }
  }
  return NULL;
}

static void remember_physical_device(VkPhysicalDevice physical_device, InstanceData* instance) {
  if (find_physical_device(physical_device) != NULL) {
    return;
  }
  for (int i = 0; i < MAX_PHYSICAL_DEVICES; i++) {
    if (g_physical_devices[i].physical_device == VK_NULL_HANDLE) {
      g_physical_devices[i].physical_device = physical_device;
      g_physical_devices[i].instance = instance;
      g_physical_devices[i].logged = 0;
      return;
    }
  }
  fprintf(stderr, LOG_PREFIX "physical device table full\n");
}

// Returns the instance a physical device belongs to, and whether its memory
// rewrite still needs logging (cleared by the caller's log).
static InstanceData* instance_of(VkPhysicalDevice physical_device, int** logged) {
  pthread_mutex_lock(&g_lock);
  PhysicalDeviceData* data = find_physical_device(physical_device);
  InstanceData* instance = data != NULL ? data->instance : NULL;
  if (logged != NULL) {
    *logged = data != NULL ? &data->logged : NULL;
  }
  pthread_mutex_unlock(&g_lock);
  return instance;
}

// --- The rewrites ------------------------------------------------------------

static void describe_flags(VkMemoryPropertyFlags flags, char* out, size_t size) {
  snprintf(out, size, "%s%s%s%s%s%s", (flags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT) ? "DL " : "",
           (flags & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT) ? "HV " : "",
           (flags & VK_MEMORY_PROPERTY_HOST_COHERENT_BIT) ? "HC " : "",
           (flags & VK_MEMORY_PROPERTY_HOST_CACHED_BIT) ? "CACHED " : "",
           (flags & VK_MEMORY_PROPERTY_LAZILY_ALLOCATED_BIT) ? "LAZY " : "",
           (flags & VK_MEMORY_PROPERTY_PROTECTED_BIT) ? "PROTECTED " : "");
}

// Whether a type stays host-visible and coherent once the uncached ones lose
// HOST_VISIBLE: one that is cached as well.
static int has_cached_coherent(const VkPhysicalDeviceMemoryProperties* properties) {
  const VkMemoryPropertyFlags wanted = VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT |
                                       VK_MEMORY_PROPERTY_HOST_COHERENT_BIT |
                                       VK_MEMORY_PROPERTY_HOST_CACHED_BIT;
  for (uint32_t i = 0; i < properties->memoryTypeCount; i++) {
    if ((properties->memoryTypes[i].propertyFlags & wanted) == wanted) {
      return 1;
    }
  }
  return 0;
}

static void rewrite_memory_properties(VkPhysicalDeviceMemoryProperties* properties, int* logged) {
  const int strip_wc = !keep_wc() && has_cached_coherent(properties);
  const int strip_protected = !keep_protected();
  const int log = logged != NULL && !*logged;
  if (log) {
    *logged = 1;
    fprintf(stderr, LOG_PREFIX "memory types (strip_wc=%d strip_protected=%d):\n", strip_wc,
            strip_protected);
    if (!keep_wc() && !strip_wc) {
      fprintf(stderr, LOG_PREFIX
              "no host-visible type is coherent and cached: "
              "write-combined types kept\n");
    }
  }
  for (uint32_t i = 0; i < properties->memoryTypeCount; i++) {
    VkMemoryPropertyFlags before = properties->memoryTypes[i].propertyFlags;
    VkMemoryPropertyFlags after = before;
    if (strip_protected) {
      after &= ~VK_MEMORY_PROPERTY_PROTECTED_BIT;
    }
    if (strip_wc && (after & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT) &&
        !(after & VK_MEMORY_PROPERTY_HOST_CACHED_BIT)) {
      after &= ~(VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT);
    }
    properties->memoryTypes[i].propertyFlags = after;
    if (log) {
      char b[64];
      char a[64];
      describe_flags(before, b, sizeof(b));
      describe_flags(after, a, sizeof(a));
      fprintf(stderr, LOG_PREFIX "  type %u heap %u: %s-> %s%s\n", i,
              properties->memoryTypes[i].heapIndex, b, a, before == after ? "" : "(changed)");
    }
  }
}

static void rewrite_features2(VkPhysicalDeviceFeatures2* features) {
  if (keep_protected()) {
    return;
  }
  for (VkBaseOutStructure* next = (VkBaseOutStructure*)features->pNext; next != NULL;
       next = next->pNext) {
    if (next->sType == VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROTECTED_MEMORY_FEATURES) {
      ((VkPhysicalDeviceProtectedMemoryFeatures*)next)->protectedMemory = VK_FALSE;
    } else if (next->sType == VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_1_FEATURES) {
      ((VkPhysicalDeviceVulkan11Features*)next)->protectedMemory = VK_FALSE;
    }
  }
}

// --- Format query log (CAMELLIA_LAYER_LOG_FORMATS) -----------------------------

#define MAX_FORMAT_KEYS 512

typedef struct {
  uint32_t kind;  // 1: image format properties, 2: format properties
  uint32_t format;
  uint32_t type;
  uint32_t tiling;
  uint32_t usage;
  uint32_t flags;
  int32_t result;
} FormatKey;

static FormatKey g_format_keys[MAX_FORMAT_KEYS];
static int g_format_key_count;

// True the first time a key is seen (or once the table is full: log anyway).
static int first_sighting(const FormatKey* key) {
  pthread_mutex_lock(&g_lock);
  for (int i = 0; i < g_format_key_count; i++) {
    if (memcmp(&g_format_keys[i], key, sizeof(*key)) == 0) {
      pthread_mutex_unlock(&g_lock);
      return 0;
    }
  }
  if (g_format_key_count < MAX_FORMAT_KEYS) {
    g_format_keys[g_format_key_count++] = *key;
  }
  pthread_mutex_unlock(&g_lock);
  return 1;
}

static void log_image_format_query(const char* call, VkFormat format, VkImageType type,
                                   VkImageTiling tiling, VkImageUsageFlags usage,
                                   VkImageCreateFlags flags, VkResult result) {
  FormatKey key = {1, (uint32_t)format, (uint32_t)type, (uint32_t)tiling, usage, flags, result};
  if (!first_sighting(&key)) {
    return;
  }
  fprintf(stderr, LOG_PREFIX "%s: format %u type %u tiling %s usage 0x%x flags 0x%x -> %d%s\n",
          call, (uint32_t)format, (uint32_t)type,
          tiling == VK_IMAGE_TILING_OPTIMAL  ? "optimal"
          : tiling == VK_IMAGE_TILING_LINEAR ? "linear"
                                             : "other",
          usage, flags, (int)result, result == VK_SUCCESS ? "" : " (REFUSED)");
}

// --- Physical-device intercepts ------------------------------------------------

static VKAPI_ATTR void VKAPI_CALL layer_GetPhysicalDeviceMemoryProperties(
    VkPhysicalDevice physical_device, VkPhysicalDeviceMemoryProperties* properties) {
  int* logged = NULL;
  InstanceData* instance = instance_of(physical_device, &logged);
  if (instance == NULL || instance->get_memory_properties == NULL) {
    fprintf(stderr, LOG_PREFIX "unknown physical device in vkGetPhysicalDeviceMemoryProperties\n");
    abort();
  }
  instance->get_memory_properties(physical_device, properties);
  rewrite_memory_properties(properties, logged);
}

static VKAPI_ATTR void VKAPI_CALL layer_GetPhysicalDeviceMemoryProperties2(
    VkPhysicalDevice physical_device, VkPhysicalDeviceMemoryProperties2* properties) {
  int* logged = NULL;
  InstanceData* instance = instance_of(physical_device, &logged);
  if (instance == NULL || instance->get_memory_properties2 == NULL) {
    fprintf(stderr, LOG_PREFIX "unknown physical device in vkGetPhysicalDeviceMemoryProperties2\n");
    abort();
  }
  instance->get_memory_properties2(physical_device, properties);
  rewrite_memory_properties(&properties->memoryProperties, logged);
}

static VKAPI_ATTR void VKAPI_CALL layer_GetPhysicalDeviceFeatures2(
    VkPhysicalDevice physical_device, VkPhysicalDeviceFeatures2* features) {
  InstanceData* instance = instance_of(physical_device, NULL);
  if (instance == NULL || instance->get_features2 == NULL) {
    fprintf(stderr, LOG_PREFIX "unknown physical device in vkGetPhysicalDeviceFeatures2\n");
    abort();
  }
  instance->get_features2(physical_device, features);
  rewrite_features2(features);
}

static VKAPI_ATTR void VKAPI_CALL layer_GetPhysicalDeviceQueueFamilyProperties(
    VkPhysicalDevice physical_device, uint32_t* count, VkQueueFamilyProperties* properties) {
  InstanceData* instance = instance_of(physical_device, NULL);
  if (instance == NULL || instance->get_queue_family_properties == NULL) {
    fprintf(stderr,
            LOG_PREFIX "unknown physical device in vkGetPhysicalDeviceQueueFamilyProperties\n");
    abort();
  }
  instance->get_queue_family_properties(physical_device, count, properties);
  if (properties != NULL && !keep_protected()) {
    for (uint32_t i = 0; i < *count; i++) {
      properties[i].queueFlags &= ~VK_QUEUE_PROTECTED_BIT;
    }
  }
}

static VKAPI_ATTR void VKAPI_CALL layer_GetPhysicalDeviceQueueFamilyProperties2(
    VkPhysicalDevice physical_device, uint32_t* count, VkQueueFamilyProperties2* properties) {
  InstanceData* instance = instance_of(physical_device, NULL);
  if (instance == NULL || instance->get_queue_family_properties2 == NULL) {
    fprintf(stderr,
            LOG_PREFIX "unknown physical device in vkGetPhysicalDeviceQueueFamilyProperties2\n");
    abort();
  }
  instance->get_queue_family_properties2(physical_device, count, properties);
  if (properties != NULL && !keep_protected()) {
    for (uint32_t i = 0; i < *count; i++) {
      properties[i].queueFamilyProperties.queueFlags &= ~VK_QUEUE_PROTECTED_BIT;
    }
  }
}

static VKAPI_ATTR VkResult VKAPI_CALL layer_GetPhysicalDeviceImageFormatProperties(
    VkPhysicalDevice physical_device, VkFormat format, VkImageType type, VkImageTiling tiling,
    VkImageUsageFlags usage, VkImageCreateFlags flags, VkImageFormatProperties* properties) {
  InstanceData* instance = instance_of(physical_device, NULL);
  if (instance == NULL || instance->get_image_format_properties == NULL) {
    fprintf(stderr,
            LOG_PREFIX "unknown physical device in vkGetPhysicalDeviceImageFormatProperties\n");
    abort();
  }
  VkResult result = instance->get_image_format_properties(physical_device, format, type, tiling,
                                                          usage, flags, properties);
  if (log_formats()) {
    log_image_format_query("ImageFormatProperties", format, type, tiling, usage, flags, result);
  }
  return result;
}

static VKAPI_ATTR VkResult VKAPI_CALL layer_GetPhysicalDeviceImageFormatProperties2(
    VkPhysicalDevice physical_device, const VkPhysicalDeviceImageFormatInfo2* info,
    VkImageFormatProperties2* properties) {
  InstanceData* instance = instance_of(physical_device, NULL);
  if (instance == NULL || instance->get_image_format_properties2 == NULL) {
    fprintf(stderr,
            LOG_PREFIX "unknown physical device in vkGetPhysicalDeviceImageFormatProperties2\n");
    abort();
  }
  VkResult result = instance->get_image_format_properties2(physical_device, info, properties);
  if (log_formats()) {
    log_image_format_query("ImageFormatProperties2", info->format, info->type, info->tiling,
                           info->usage, info->flags, result);
  }
  return result;
}

static VKAPI_ATTR void VKAPI_CALL layer_GetPhysicalDeviceFormatProperties(
    VkPhysicalDevice physical_device, VkFormat format, VkFormatProperties* properties) {
  InstanceData* instance = instance_of(physical_device, NULL);
  if (instance == NULL || instance->get_format_properties == NULL) {
    fprintf(stderr, LOG_PREFIX "unknown physical device in vkGetPhysicalDeviceFormatProperties\n");
    abort();
  }
  instance->get_format_properties(physical_device, format, properties);
  if (log_formats()) {
    FormatKey key = {2,
                     (uint32_t)format,
                     0,
                     0,
                     properties->linearTilingFeatures,
                     properties->optimalTilingFeatures,
                     0};
    if (first_sighting(&key)) {
      fprintf(stderr, LOG_PREFIX "FormatProperties: format %u linear 0x%x optimal 0x%x\n",
              (uint32_t)format, properties->linearTilingFeatures,
              properties->optimalTilingFeatures);
    }
  }
}

// --- Instance chain -------------------------------------------------------------

static VKAPI_ATTR VkResult VKAPI_CALL layer_EnumeratePhysicalDevices(VkInstance instance,
                                                                     uint32_t* count,
                                                                     VkPhysicalDevice* devices) {
  pthread_mutex_lock(&g_lock);
  InstanceData* data = find_instance(instance);
  pthread_mutex_unlock(&g_lock);
  if (data == NULL) {
    return VK_ERROR_INITIALIZATION_FAILED;
  }
  VkResult result = data->enumerate_physical_devices(instance, count, devices);
  if ((result == VK_SUCCESS || result == VK_INCOMPLETE) && devices != NULL) {
    pthread_mutex_lock(&g_lock);
    for (uint32_t i = 0; i < *count; i++) {
      remember_physical_device(devices[i], data);
    }
    pthread_mutex_unlock(&g_lock);
  }
  return result;
}

static VKAPI_ATTR VkResult VKAPI_CALL layer_CreateInstance(const VkInstanceCreateInfo* create_info,
                                                           const VkAllocationCallbacks* allocator,
                                                           VkInstance* instance) {
  VkLayerInstanceCreateInfo* chain = (VkLayerInstanceCreateInfo*)create_info->pNext;
  while (chain != NULL && !(chain->sType == VK_STRUCTURE_TYPE_LOADER_INSTANCE_CREATE_INFO &&
                            chain->function == VK_LAYER_LINK_INFO)) {
    chain = (VkLayerInstanceCreateInfo*)chain->pNext;
  }
  if (chain == NULL || chain->u.pLayerInfo == NULL) {
    return VK_ERROR_INITIALIZATION_FAILED;
  }
  PFN_vkGetInstanceProcAddr next_gipa = chain->u.pLayerInfo->pfnNextGetInstanceProcAddr;
  chain->u.pLayerInfo = chain->u.pLayerInfo->pNext;

  PFN_vkCreateInstance next_create =
      (PFN_vkCreateInstance)next_gipa(VK_NULL_HANDLE, "vkCreateInstance");
  if (next_create == NULL) {
    return VK_ERROR_INITIALIZATION_FAILED;
  }
  VkResult result = next_create(create_info, allocator, instance);
  if (result != VK_SUCCESS) {
    return result;
  }

  InstanceData data = {0};
  data.instance = *instance;
  data.gipa = next_gipa;
#define LOAD(field, type, name) data.field = (type)next_gipa(*instance, name)
  LOAD(destroy_instance, PFN_vkDestroyInstance, "vkDestroyInstance");
  LOAD(enumerate_physical_devices, PFN_vkEnumeratePhysicalDevices, "vkEnumeratePhysicalDevices");
  LOAD(get_memory_properties, PFN_vkGetPhysicalDeviceMemoryProperties,
       "vkGetPhysicalDeviceMemoryProperties");
  LOAD(get_memory_properties2, PFN_vkGetPhysicalDeviceMemoryProperties2,
       "vkGetPhysicalDeviceMemoryProperties2");
  if (data.get_memory_properties2 == NULL) {
    LOAD(get_memory_properties2, PFN_vkGetPhysicalDeviceMemoryProperties2,
         "vkGetPhysicalDeviceMemoryProperties2KHR");
  }
  LOAD(get_features2, PFN_vkGetPhysicalDeviceFeatures2, "vkGetPhysicalDeviceFeatures2");
  if (data.get_features2 == NULL) {
    LOAD(get_features2, PFN_vkGetPhysicalDeviceFeatures2, "vkGetPhysicalDeviceFeatures2KHR");
  }
  LOAD(get_queue_family_properties, PFN_vkGetPhysicalDeviceQueueFamilyProperties,
       "vkGetPhysicalDeviceQueueFamilyProperties");
  LOAD(get_queue_family_properties2, PFN_vkGetPhysicalDeviceQueueFamilyProperties2,
       "vkGetPhysicalDeviceQueueFamilyProperties2");
  if (data.get_queue_family_properties2 == NULL) {
    LOAD(get_queue_family_properties2, PFN_vkGetPhysicalDeviceQueueFamilyProperties2,
         "vkGetPhysicalDeviceQueueFamilyProperties2KHR");
  }
  LOAD(get_image_format_properties, PFN_vkGetPhysicalDeviceImageFormatProperties,
       "vkGetPhysicalDeviceImageFormatProperties");
  LOAD(get_image_format_properties2, PFN_vkGetPhysicalDeviceImageFormatProperties2,
       "vkGetPhysicalDeviceImageFormatProperties2");
  if (data.get_image_format_properties2 == NULL) {
    LOAD(get_image_format_properties2, PFN_vkGetPhysicalDeviceImageFormatProperties2,
         "vkGetPhysicalDeviceImageFormatProperties2KHR");
  }
  LOAD(get_format_properties, PFN_vkGetPhysicalDeviceFormatProperties,
       "vkGetPhysicalDeviceFormatProperties");
#undef LOAD

  pthread_mutex_lock(&g_lock);
  int stored = 0;
  for (int i = 0; i < MAX_INSTANCES; i++) {
    if (g_instances[i].instance == VK_NULL_HANDLE) {
      g_instances[i] = data;
      stored = 1;
      break;
    }
  }
  pthread_mutex_unlock(&g_lock);
  if (!stored) {
    fprintf(stderr, LOG_PREFIX "instance table full\n");
    data.destroy_instance(*instance, allocator);
    return VK_ERROR_INITIALIZATION_FAILED;
  }
  fprintf(stderr, LOG_PREFIX "loaded into instance %p (strip_wc=%d strip_protected=%d)\n",
          (void*)*instance, !keep_wc(), !keep_protected());
  return VK_SUCCESS;
}

static VKAPI_ATTR void VKAPI_CALL layer_DestroyInstance(VkInstance instance,
                                                        const VkAllocationCallbacks* allocator) {
  pthread_mutex_lock(&g_lock);
  InstanceData* data = find_instance(instance);
  PFN_vkDestroyInstance destroy = data != NULL ? data->destroy_instance : NULL;
  if (data != NULL) {
    for (int i = 0; i < MAX_PHYSICAL_DEVICES; i++) {
      if (g_physical_devices[i].instance == data) {
        memset(&g_physical_devices[i], 0, sizeof(g_physical_devices[i]));
      }
    }
    memset(data, 0, sizeof(*data));
  }
  pthread_mutex_unlock(&g_lock);
  if (destroy != NULL) {
    destroy(instance, allocator);
  }
}

// --- Device chain (pass-through; required of a layer in the device chain) ------

static VKAPI_ATTR void VKAPI_CALL layer_DestroyDevice(VkDevice device,
                                                      const VkAllocationCallbacks* allocator) {
  pthread_mutex_lock(&g_lock);
  DeviceData* data = find_device(device);
  PFN_vkDestroyDevice destroy = data != NULL ? data->destroy_device : NULL;
  if (data != NULL) {
    memset(data, 0, sizeof(*data));
  }
  pthread_mutex_unlock(&g_lock);
  if (destroy != NULL) {
    destroy(device, allocator);
  }
}

static VKAPI_ATTR VkResult VKAPI_CALL layer_CreateDevice(VkPhysicalDevice physical_device,
                                                         const VkDeviceCreateInfo* create_info,
                                                         const VkAllocationCallbacks* allocator,
                                                         VkDevice* device) {
  VkLayerDeviceCreateInfo* chain = (VkLayerDeviceCreateInfo*)create_info->pNext;
  while (chain != NULL && !(chain->sType == VK_STRUCTURE_TYPE_LOADER_DEVICE_CREATE_INFO &&
                            chain->function == VK_LAYER_LINK_INFO)) {
    chain = (VkLayerDeviceCreateInfo*)chain->pNext;
  }
  if (chain == NULL || chain->u.pLayerInfo == NULL) {
    return VK_ERROR_INITIALIZATION_FAILED;
  }
  PFN_vkGetInstanceProcAddr next_gipa = chain->u.pLayerInfo->pfnNextGetInstanceProcAddr;
  PFN_vkGetDeviceProcAddr next_gdpa = chain->u.pLayerInfo->pfnNextGetDeviceProcAddr;
  chain->u.pLayerInfo = chain->u.pLayerInfo->pNext;

  InstanceData* instance = instance_of(physical_device, NULL);
  PFN_vkCreateDevice next_create = (PFN_vkCreateDevice)next_gipa(
      instance != NULL ? instance->instance : VK_NULL_HANDLE, "vkCreateDevice");
  if (next_create == NULL) {
    return VK_ERROR_INITIALIZATION_FAILED;
  }
  VkResult result = next_create(physical_device, create_info, allocator, device);
  if (result != VK_SUCCESS) {
    return result;
  }

  pthread_mutex_lock(&g_lock);
  int stored = 0;
  for (int i = 0; i < MAX_DEVICES; i++) {
    if (g_devices[i].device == VK_NULL_HANDLE) {
      g_devices[i].device = *device;
      g_devices[i].gdpa = next_gdpa;
      g_devices[i].destroy_device = (PFN_vkDestroyDevice)next_gdpa(*device, "vkDestroyDevice");
      stored = 1;
      break;
    }
  }
  pthread_mutex_unlock(&g_lock);
  if (!stored) {
    fprintf(stderr, LOG_PREFIX "device table full\n");
    PFN_vkDestroyDevice destroy = (PFN_vkDestroyDevice)next_gdpa(*device, "vkDestroyDevice");
    destroy(*device, allocator);
    return VK_ERROR_INITIALIZATION_FAILED;
  }
  return VK_SUCCESS;
}

// --- Entry points ---------------------------------------------------------------

EXPORT VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL vkGetDeviceProcAddr(VkDevice device,
                                                                    const char* name);

EXPORT VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL vkGetInstanceProcAddr(VkInstance instance,
                                                                      const char* name) {
#define INTERCEPT(fn, impl)          \
  if (strcmp(name, fn) == 0) {       \
    return (PFN_vkVoidFunction)impl; \
  }
  INTERCEPT("vkGetInstanceProcAddr", vkGetInstanceProcAddr);
  INTERCEPT("vkCreateInstance", layer_CreateInstance);
  INTERCEPT("vkDestroyInstance", layer_DestroyInstance);
  INTERCEPT("vkEnumeratePhysicalDevices", layer_EnumeratePhysicalDevices);
  INTERCEPT("vkCreateDevice", layer_CreateDevice);
  INTERCEPT("vkGetDeviceProcAddr", vkGetDeviceProcAddr);
  INTERCEPT("vkDestroyDevice", layer_DestroyDevice);
  INTERCEPT("vkGetPhysicalDeviceMemoryProperties", layer_GetPhysicalDeviceMemoryProperties);
  INTERCEPT("vkGetPhysicalDeviceMemoryProperties2", layer_GetPhysicalDeviceMemoryProperties2);
  INTERCEPT("vkGetPhysicalDeviceMemoryProperties2KHR", layer_GetPhysicalDeviceMemoryProperties2);
  INTERCEPT("vkGetPhysicalDeviceFeatures2", layer_GetPhysicalDeviceFeatures2);
  INTERCEPT("vkGetPhysicalDeviceFeatures2KHR", layer_GetPhysicalDeviceFeatures2);
  INTERCEPT("vkGetPhysicalDeviceQueueFamilyProperties",
            layer_GetPhysicalDeviceQueueFamilyProperties);
  INTERCEPT("vkGetPhysicalDeviceQueueFamilyProperties2",
            layer_GetPhysicalDeviceQueueFamilyProperties2);
  INTERCEPT("vkGetPhysicalDeviceQueueFamilyProperties2KHR",
            layer_GetPhysicalDeviceQueueFamilyProperties2);
  if (log_formats()) {
    INTERCEPT("vkGetPhysicalDeviceImageFormatProperties",
              layer_GetPhysicalDeviceImageFormatProperties);
    INTERCEPT("vkGetPhysicalDeviceImageFormatProperties2",
              layer_GetPhysicalDeviceImageFormatProperties2);
    INTERCEPT("vkGetPhysicalDeviceImageFormatProperties2KHR",
              layer_GetPhysicalDeviceImageFormatProperties2);
    INTERCEPT("vkGetPhysicalDeviceFormatProperties", layer_GetPhysicalDeviceFormatProperties);
  }
#undef INTERCEPT

  pthread_mutex_lock(&g_lock);
  InstanceData* data = find_instance(instance);
  PFN_vkGetInstanceProcAddr next = data != NULL ? data->gipa : NULL;
  pthread_mutex_unlock(&g_lock);
  return next != NULL ? next(instance, name) : NULL;
}

EXPORT VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL vkGetDeviceProcAddr(VkDevice device,
                                                                    const char* name) {
  if (strcmp(name, "vkGetDeviceProcAddr") == 0) {
    return (PFN_vkVoidFunction)vkGetDeviceProcAddr;
  }
  if (strcmp(name, "vkDestroyDevice") == 0) {
    return (PFN_vkVoidFunction)layer_DestroyDevice;
  }
  pthread_mutex_lock(&g_lock);
  DeviceData* data = find_device(device);
  PFN_vkGetDeviceProcAddr next = data != NULL ? data->gdpa : NULL;
  pthread_mutex_unlock(&g_lock);
  return next != NULL ? next(device, name) : NULL;
}
