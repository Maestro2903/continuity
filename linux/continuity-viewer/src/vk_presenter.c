#define VK_USE_PLATFORM_WAYLAND_KHR
#define VK_USE_PLATFORM_XLIB_KHR
#define VK_USE_PLATFORM_XCB_KHR
#include <libavutil/frame.h>
#include <libavutil/hwcontext_drm.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <vulkan/vulkan.h>

#include "spv_shaders.h"

#define MAX_SWAP_IMAGES 8

static int vk_ok(VkResult result, const char *call) {
    if (result == VK_SUCCESS) return 1;
    fprintf(stderr, "vk_presenter: %s failed (VkResult %d)\n", call, result);
    return 0;
}

#define VK_OK(call) vk_ok((call), #call)

typedef struct {
    VkInstance instance;
    VkPhysicalDevice phys;
    VkDevice device;
    VkQueue queue;
    uint32_t queue_family;
    VkSurfaceKHR surface;

    VkSwapchainKHR swapchain;
    VkFormat swap_fmt;
    VkExtent2D swap_extent;
    uint32_t swap_count;
    VkImage swap_images[MAX_SWAP_IMAGES];
    VkImageView swap_views[MAX_SWAP_IMAGES];
    VkFramebuffer swap_fbs[MAX_SWAP_IMAGES];

    VkRenderPass render_pass;
    VkSamplerYcbcrConversion ycbcr_conv;
    VkSampler ycbcr_sampler;
    VkDescriptorSetLayout desc_layout;
    VkDescriptorPool desc_pool;
    VkDescriptorSet desc_set;
    VkPipelineLayout pipe_layout;
    VkPipeline pipeline;

    VkCommandPool cmd_pool;
    VkCommandBuffer cmd_buf;
    VkSemaphore sem_acquire;
    VkSemaphore sem_present;
    VkFence fence;

    PFN_vkGetMemoryFdPropertiesKHR pfn_get_mem_fd_props;
} VkPresenter;

static int find_mem_type(VkPresenter *p, uint32_t type_bits, VkMemoryPropertyFlags props) {
    VkPhysicalDeviceMemoryProperties mp;
    vkGetPhysicalDeviceMemoryProperties(p->phys, &mp);
    for (uint32_t i = 0; i < mp.memoryTypeCount; i++) {
        if ((type_bits & (1u << i)) && (mp.memoryTypes[i].propertyFlags & props) == props) {
            return (int)i;
        }
    }
    for (uint32_t i = 0; i < mp.memoryTypeCount; i++) {
        if (type_bits & (1u << i)) return (int)i;
    }
    return -1;
}

static void destroy_swapchain(VkPresenter *p) {
    for (uint32_t i = 0; i < p->swap_count; i++) {
        if (p->swap_fbs[i]) vkDestroyFramebuffer(p->device, p->swap_fbs[i], NULL);
        if (p->swap_views[i]) vkDestroyImageView(p->device, p->swap_views[i], NULL);
        p->swap_fbs[i] = VK_NULL_HANDLE;
        p->swap_views[i] = VK_NULL_HANDLE;
    }
    p->swap_count = 0;
    if (p->swapchain) {
        vkDestroySwapchainKHR(p->device, p->swapchain, NULL);
        p->swapchain = VK_NULL_HANDLE;
    }
}

static int create_swapchain(VkPresenter *p, uint32_t width, uint32_t height) {
    VkSurfaceCapabilitiesKHR caps;
    if (!VK_OK(vkGetPhysicalDeviceSurfaceCapabilitiesKHR(p->phys, p->surface, &caps))) {
        return -1;
    }

    uint32_t fmt_count = 0;
    if (!VK_OK(vkGetPhysicalDeviceSurfaceFormatsKHR(p->phys, p->surface, &fmt_count, NULL))) return -1;
    if (fmt_count == 0) {
        fprintf(stderr, "vk_presenter: vkGetPhysicalDeviceSurfaceFormatsKHR returned no formats\n");
        return -1;
    }
    VkSurfaceFormatKHR fmts[32];
    if (fmt_count > 32) fmt_count = 32;
    VkResult fmts_result = vkGetPhysicalDeviceSurfaceFormatsKHR(p->phys, p->surface, &fmt_count, fmts);
    if (fmts_result != VK_INCOMPLETE && !vk_ok(fmts_result, "vkGetPhysicalDeviceSurfaceFormatsKHR")) return -1;

    VkSurfaceFormatKHR chosen = fmts[0];
    for (uint32_t i = 0; i < fmt_count; i++) {
        if ((fmts[i].format == VK_FORMAT_B8G8R8A8_UNORM || fmts[i].format == VK_FORMAT_R8G8B8A8_UNORM) &&
            fmts[i].colorSpace == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR) {
            chosen = fmts[i];
            break;
        }
    }
    p->swap_fmt = chosen.format;

    VkExtent2D ext = caps.currentExtent;
    if (ext.width == UINT32_MAX || ext.width == 0 || ext.height == 0) {
        ext.width = width > 0 ? width : 360;
        ext.height = height > 0 ? height : 720;
    }
    if (ext.width < caps.minImageExtent.width) ext.width = caps.minImageExtent.width;
    if (ext.width > caps.maxImageExtent.width) ext.width = caps.maxImageExtent.width;
    if (ext.height < caps.minImageExtent.height) ext.height = caps.minImageExtent.height;
    if (ext.height > caps.maxImageExtent.height) ext.height = caps.maxImageExtent.height;
    p->swap_extent = ext;

    uint32_t pm_count = 0;
    if (!VK_OK(vkGetPhysicalDeviceSurfacePresentModesKHR(p->phys, p->surface, &pm_count, NULL))) return -1;
    VkPresentModeKHR pms[16];
    if (pm_count > 16) pm_count = 16;
    VkResult pms_result = vkGetPhysicalDeviceSurfacePresentModesKHR(p->phys, p->surface, &pm_count, pms);
    if (pms_result != VK_INCOMPLETE && !vk_ok(pms_result, "vkGetPhysicalDeviceSurfacePresentModesKHR")) return -1;
    VkPresentModeKHR present_mode = VK_PRESENT_MODE_FIFO_KHR;
    for (uint32_t i = 0; i < pm_count; i++) {
        if (pms[i] == VK_PRESENT_MODE_MAILBOX_KHR) {
            present_mode = VK_PRESENT_MODE_MAILBOX_KHR;
            break;
        }
    }

    uint32_t img_count = caps.minImageCount + 1;
    if (caps.maxImageCount > 0 && img_count > caps.maxImageCount) {
        img_count = caps.maxImageCount;
    }
    if (img_count > MAX_SWAP_IMAGES) img_count = MAX_SWAP_IMAGES;

    VkSwapchainCreateInfoKHR sci = {
        .sType = VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR,
        .surface = p->surface,
        .minImageCount = img_count,
        .imageFormat = chosen.format,
        .imageColorSpace = chosen.colorSpace,
        .imageExtent = ext,
        .imageArrayLayers = 1,
        .imageUsage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
        .imageSharingMode = VK_SHARING_MODE_EXCLUSIVE,
        .preTransform = caps.currentTransform,
        .compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR,
        .presentMode = present_mode,
        .clipped = VK_TRUE,
        .oldSwapchain = VK_NULL_HANDLE,
    };
    if (!VK_OK(vkCreateSwapchainKHR(p->device, &sci, NULL, &p->swapchain))) {
        return -1;
    }

    uint32_t actual = MAX_SWAP_IMAGES;
    if (!VK_OK(vkGetSwapchainImagesKHR(p->device, p->swapchain, &actual, p->swap_images))) return -1;
    p->swap_count = actual;

    if (!p->render_pass) {
        VkAttachmentDescription att = {
            .format = p->swap_fmt,
            .samples = VK_SAMPLE_COUNT_1_BIT,
            .loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR,
            .storeOp = VK_ATTACHMENT_STORE_OP_STORE,
            .stencilLoadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE,
            .stencilStoreOp = VK_ATTACHMENT_STORE_OP_DONT_CARE,
            .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
            .finalLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
        };
        VkAttachmentReference ref = { .attachment = 0, .layout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL };
        VkSubpassDescription sub = {
            .pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS,
            .colorAttachmentCount = 1,
            .pColorAttachments = &ref,
        };
        VkSubpassDependency dep = {
            .srcSubpass = VK_SUBPASS_EXTERNAL,
            .dstSubpass = 0,
            .srcStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
            .dstStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
            .dstAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
        };
        VkRenderPassCreateInfo rpi = {
            .sType = VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO,
            .attachmentCount = 1,
            .pAttachments = &att,
            .subpassCount = 1,
            .pSubpasses = &sub,
            .dependencyCount = 1,
            .pDependencies = &dep,
        };
        if (!VK_OK(vkCreateRenderPass(p->device, &rpi, NULL, &p->render_pass))) {
            return -1;
        }
    }

    for (uint32_t i = 0; i < p->swap_count; i++) {
        VkImageViewCreateInfo ivci = {
            .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
            .image = p->swap_images[i],
            .viewType = VK_IMAGE_VIEW_TYPE_2D,
            .format = p->swap_fmt,
            .subresourceRange = {
                .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT,
                .baseMipLevel = 0,
                .levelCount = 1,
                .baseArrayLayer = 0,
                .layerCount = 1,
            },
        };
        if (!VK_OK(vkCreateImageView(p->device, &ivci, NULL, &p->swap_views[i]))) {
            return -1;
        }
        VkFramebufferCreateInfo fci = {
            .sType = VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO,
            .renderPass = p->render_pass,
            .attachmentCount = 1,
            .pAttachments = &p->swap_views[i],
            .width = ext.width,
            .height = ext.height,
            .layers = 1,
        };
        if (!VK_OK(vkCreateFramebuffer(p->device, &fci, NULL, &p->swap_fbs[i]))) {
            return -1;
        }
    }
    return 0;
}

static VkShaderModule make_shader(VkDevice dev, const uint32_t *code, size_t bytes) {
    VkShaderModuleCreateInfo ci = {
        .sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
        .codeSize = bytes,
        .pCode = code,
    };
    VkShaderModule mod = VK_NULL_HANDLE;
    vkCreateShaderModule(dev, &ci, NULL, &mod);
    return mod;
}

static int create_pipeline(VkPresenter *p) {
    VkSamplerYcbcrConversionCreateInfo yci = {
        .sType = VK_STRUCTURE_TYPE_SAMPLER_YCBCR_CONVERSION_CREATE_INFO,
        .format = VK_FORMAT_G8_B8R8_2PLANE_420_UNORM,
        .ycbcrModel = VK_SAMPLER_YCBCR_MODEL_CONVERSION_YCBCR_709,
        .ycbcrRange = VK_SAMPLER_YCBCR_RANGE_ITU_NARROW,
        .components = {
            VK_COMPONENT_SWIZZLE_IDENTITY,
            VK_COMPONENT_SWIZZLE_IDENTITY,
            VK_COMPONENT_SWIZZLE_IDENTITY,
            VK_COMPONENT_SWIZZLE_IDENTITY,
        },
        .xChromaOffset = VK_CHROMA_LOCATION_MIDPOINT,
        .yChromaOffset = VK_CHROMA_LOCATION_MIDPOINT,
        .chromaFilter = VK_FILTER_LINEAR,
    };
    VkResult r;
    if ((r = vkCreateSamplerYcbcrConversion(p->device, &yci, NULL, &p->ycbcr_conv)) != VK_SUCCESS) {
        fprintf(stderr, "vk_presenter: vkCreateSamplerYcbcrConversion failed: %d\n", r);
        return -1;
    }

    VkSamplerYcbcrConversionInfo yinfo = {
        .sType = VK_STRUCTURE_TYPE_SAMPLER_YCBCR_CONVERSION_INFO,
        .conversion = p->ycbcr_conv,
    };
    VkSamplerCreateInfo sci = {
        .sType = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO,
        .pNext = &yinfo,
        .magFilter = VK_FILTER_LINEAR,
        .minFilter = VK_FILTER_LINEAR,
        .mipmapMode = VK_SAMPLER_MIPMAP_MODE_NEAREST,
        .addressModeU = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
        .addressModeV = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
        .addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
    };
    if ((r = vkCreateSampler(p->device, &sci, NULL, &p->ycbcr_sampler)) != VK_SUCCESS) {
        fprintf(stderr, "vk_presenter: vkCreateSampler failed: %d\n", r);
        return -1;
    }

    VkDescriptorSetLayoutBinding bind = {
        .binding = 0,
        .descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
        .descriptorCount = 1,
        .stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT,
        .pImmutableSamplers = &p->ycbcr_sampler,
    };
    VkDescriptorSetLayoutCreateInfo dsl = {
        .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
        .bindingCount = 1,
        .pBindings = &bind,
    };
    if ((r = vkCreateDescriptorSetLayout(p->device, &dsl, NULL, &p->desc_layout)) != VK_SUCCESS) {
        fprintf(stderr, "vk_presenter: dsl failed: %d\n", r);
        return -1;
    }

    VkDescriptorPoolSize psz = { .type = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, .descriptorCount = 4 };
    VkDescriptorPoolCreateInfo dpci = {
        .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
        .maxSets = 1,
        .poolSizeCount = 1,
        .pPoolSizes = &psz,
    };
    if ((r = vkCreateDescriptorPool(p->device, &dpci, NULL, &p->desc_pool)) != VK_SUCCESS) {
        fprintf(stderr, "vk_presenter: dpci failed: %d\n", r);
        return -1;
    }
    VkDescriptorSetAllocateInfo dsai = {
        .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
        .descriptorPool = p->desc_pool,
        .descriptorSetCount = 1,
        .pSetLayouts = &p->desc_layout,
    };
    if ((r = vkAllocateDescriptorSets(p->device, &dsai, &p->desc_set)) != VK_SUCCESS) {
        fprintf(stderr, "vk_presenter: dsai failed: %d\n", r);
        return -1;
    }

    VkPushConstantRange pcr = {
        .stageFlags = VK_SHADER_STAGE_VERTEX_BIT,
        .offset = 0,
        .size = sizeof(float) * 4,
    };
    VkPipelineLayoutCreateInfo plci = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
        .setLayoutCount = 1,
        .pSetLayouts = &p->desc_layout,
        .pushConstantRangeCount = 1,
        .pPushConstantRanges = &pcr,
    };
    if ((r = vkCreatePipelineLayout(p->device, &plci, NULL, &p->pipe_layout)) != VK_SUCCESS) {
        fprintf(stderr, "vk_presenter: plci failed: %d\n", r);
        return -1;
    }

    VkShaderModule vs = make_shader(p->device, quad_vert_spv, sizeof(quad_vert_spv));
    VkShaderModule fs = make_shader(p->device, quad_frag_spv, sizeof(quad_frag_spv));
    if (!vs || !fs) {
        fprintf(stderr, "vk_presenter: shader failed vs=%p fs=%p\n", (void *)vs, (void *)fs);
        return -1;
    }

    VkPipelineShaderStageCreateInfo stages[2] = {
        {
            .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
            .stage = VK_SHADER_STAGE_VERTEX_BIT,
            .module = vs,
            .pName = "main",
        },
        {
            .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
            .stage = VK_SHADER_STAGE_FRAGMENT_BIT,
            .module = fs,
            .pName = "main",
        },
    };
    VkPipelineVertexInputStateCreateInfo vi = { .sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO };
    VkPipelineInputAssemblyStateCreateInfo ia = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
        .topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST,
    };
    VkPipelineViewportStateCreateInfo vp = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
        .viewportCount = 1,
        .scissorCount = 1,
    };
    VkPipelineRasterizationStateCreateInfo rs = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
        .polygonMode = VK_POLYGON_MODE_FILL,
        .cullMode = VK_CULL_MODE_NONE,
        .frontFace = VK_FRONT_FACE_CLOCKWISE,
        .lineWidth = 1.0f,
    };
    VkPipelineMultisampleStateCreateInfo ms = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
        .rasterizationSamples = VK_SAMPLE_COUNT_1_BIT,
    };
    VkPipelineColorBlendAttachmentState cba = {
        .colorWriteMask = VK_COLOR_COMPONENT_R_BIT | VK_COLOR_COMPONENT_G_BIT |
                          VK_COLOR_COMPONENT_B_BIT | VK_COLOR_COMPONENT_A_BIT,
    };
    VkPipelineColorBlendStateCreateInfo cb = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
        .attachmentCount = 1,
        .pAttachments = &cba,
    };
    VkDynamicState dyn_states[2] = { VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR };
    VkPipelineDynamicStateCreateInfo dyn = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO,
        .dynamicStateCount = 2,
        .pDynamicStates = dyn_states,
    };
    VkGraphicsPipelineCreateInfo gpci = {
        .sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
        .stageCount = 2,
        .pStages = stages,
        .pVertexInputState = &vi,
        .pInputAssemblyState = &ia,
        .pViewportState = &vp,
        .pRasterizationState = &rs,
        .pMultisampleState = &ms,
        .pColorBlendState = &cb,
        .pDynamicState = &dyn,
        .layout = p->pipe_layout,
        .renderPass = p->render_pass,
        .subpass = 0,
    };
    VkResult res = vkCreateGraphicsPipelines(p->device, VK_NULL_HANDLE, 1, &gpci, NULL, &p->pipeline);
    if (res != VK_SUCCESS) {
        fprintf(stderr, "vk_presenter: vkCreateGraphicsPipelines failed: %d\n", res);
    }
    vkDestroyShaderModule(p->device, vs, NULL);
    vkDestroyShaderModule(p->device, fs, NULL);
    return res == VK_SUCCESS ? 0 : -1;
}

void vk_presenter_destroy(void *ptr) {
    VkPresenter *p = (VkPresenter *)ptr;
    if (!p) return;
    if (p->device) vkDeviceWaitIdle(p->device);
    destroy_swapchain(p);
    if (p->fence) vkDestroyFence(p->device, p->fence, NULL);
    if (p->sem_acquire) vkDestroySemaphore(p->device, p->sem_acquire, NULL);
    if (p->sem_present) vkDestroySemaphore(p->device, p->sem_present, NULL);
    if (p->cmd_pool) vkDestroyCommandPool(p->device, p->cmd_pool, NULL);
    if (p->pipeline) vkDestroyPipeline(p->device, p->pipeline, NULL);
    if (p->pipe_layout) vkDestroyPipelineLayout(p->device, p->pipe_layout, NULL);
    if (p->desc_pool) vkDestroyDescriptorPool(p->device, p->desc_pool, NULL);
    if (p->desc_layout) vkDestroyDescriptorSetLayout(p->device, p->desc_layout, NULL);
    if (p->ycbcr_sampler) vkDestroySampler(p->device, p->ycbcr_sampler, NULL);
    if (p->ycbcr_conv) vkDestroySamplerYcbcrConversion(p->device, p->ycbcr_conv, NULL);
    if (p->render_pass) vkDestroyRenderPass(p->device, p->render_pass, NULL);
    if (p->device) vkDestroyDevice(p->device, NULL);
    if (p->surface) vkDestroySurfaceKHR(p->instance, p->surface, NULL);
    if (p->instance) vkDestroyInstance(p->instance, NULL);
    free(p);
}

enum { SURFACE_WAYLAND, SURFACE_XLIB, SURFACE_XCB };

static int check_instance_extensions(const char *const *required, uint32_t count) {
    uint32_t available_count = 0;
    if (!VK_OK(vkEnumerateInstanceExtensionProperties(NULL, &available_count, NULL))) return 0;
    VkExtensionProperties *available = calloc(available_count ? available_count : 1, sizeof(*available));
    if (!available) return 0;
    int ok = VK_OK(vkEnumerateInstanceExtensionProperties(NULL, &available_count, available));
    for (uint32_t i = 0; ok && i < count; i++) {
        uint32_t j = 0;
        while (j < available_count && strcmp(required[i], available[j].extensionName) != 0) j++;
        if (j == available_count) {
            fprintf(stderr, "vk_presenter: vkCreateInstance requires unavailable extension %s\n",
                    required[i]);
            ok = 0;
        }
    }
    free(available);
    return ok;
}

static int create_surface(VkPresenter *p, uint32_t platform, void *display, void *surface,
                          unsigned long xid) {
    switch (platform) {
    case SURFACE_WAYLAND: {
        VkWaylandSurfaceCreateInfoKHR info = {
            .sType = VK_STRUCTURE_TYPE_WAYLAND_SURFACE_CREATE_INFO_KHR,
            .display = display,
            .surface = surface,
        };
        return VK_OK(vkCreateWaylandSurfaceKHR(p->instance, &info, NULL, &p->surface));
    }
    case SURFACE_XLIB: {
        VkXlibSurfaceCreateInfoKHR info = {
            .sType = VK_STRUCTURE_TYPE_XLIB_SURFACE_CREATE_INFO_KHR,
            .dpy = display,
            .window = xid,
        };
        return VK_OK(vkCreateXlibSurfaceKHR(p->instance, &info, NULL, &p->surface));
    }
    case SURFACE_XCB: {
        VkXcbSurfaceCreateInfoKHR info = {
            .sType = VK_STRUCTURE_TYPE_XCB_SURFACE_CREATE_INFO_KHR,
            .connection = display,
            .window = (xcb_window_t)xid,
        };
        return VK_OK(vkCreateXcbSurfaceKHR(p->instance, &info, NULL, &p->surface));
    }
    }
    return 0;
}

void *vk_presenter_create(uint32_t platform, void *display, void *surface, unsigned long xid,
                          uint32_t width, uint32_t height) {
    const char *platform_extensions[] = {
        VK_KHR_WAYLAND_SURFACE_EXTENSION_NAME,
        VK_KHR_XLIB_SURFACE_EXTENSION_NAME,
        VK_KHR_XCB_SURFACE_EXTENSION_NAME,
    };
    if (platform > SURFACE_XCB || !display || (platform == SURFACE_WAYLAND ? !surface : !xid)) {
        fprintf(stderr, "vk_presenter: invalid native window handles\n");
        return NULL;
    }
    const char *inst_exts[] = { VK_KHR_SURFACE_EXTENSION_NAME, platform_extensions[platform] };
    if (!check_instance_extensions(inst_exts, 2)) return NULL;
    VkPresenter *p = calloc(1, sizeof(*p));
    if (!p) return NULL;

    VkApplicationInfo app = {
        .sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
        .pApplicationName = "ProjectContinuity",
        .apiVersion = VK_API_VERSION_1_2,
    };
    VkInstanceCreateInfo ici = {
        .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
        .pApplicationInfo = &app,
        .enabledExtensionCount = 2,
        .ppEnabledExtensionNames = inst_exts,
    };
    if (!VK_OK(vkCreateInstance(&ici, NULL, &p->instance)) ||
        !create_surface(p, platform, display, surface, xid)) {
        vk_presenter_destroy(p);
        return NULL;
    }

    uint32_t dev_count = 0;
    if (!VK_OK(vkEnumeratePhysicalDevices(p->instance, &dev_count, NULL)) || dev_count == 0) {
        if (dev_count == 0) fprintf(stderr, "vk_presenter: vkEnumeratePhysicalDevices found no devices\n");
        vk_presenter_destroy(p);
        return NULL;
    }
    VkPhysicalDevice devs[16];
    if (dev_count > 16) dev_count = 16;
    VkResult enumeration = vkEnumeratePhysicalDevices(p->instance, &dev_count, devs);
    if (enumeration != VK_INCOMPLETE && !vk_ok(enumeration, "vkEnumeratePhysicalDevices")) {
        vk_presenter_destroy(p);
        return NULL;
    }

    int found = 0;
    for (uint32_t i = 0; i < dev_count && !found; i++) {
        uint32_t qcount = 0;
        vkGetPhysicalDeviceQueueFamilyProperties(devs[i], &qcount, NULL);
        VkQueueFamilyProperties qprops[32];
        if (qcount > 32) qcount = 32;
        vkGetPhysicalDeviceQueueFamilyProperties(devs[i], &qcount, qprops);
        for (uint32_t q = 0; q < qcount; q++) {
            VkBool32 present = VK_FALSE;
            if (!VK_OK(vkGetPhysicalDeviceSurfaceSupportKHR(devs[i], q, p->surface, &present))) continue;
            if ((qprops[q].queueFlags & VK_QUEUE_GRAPHICS_BIT) && present) {
                p->phys = devs[i];
                p->queue_family = q;
                found = 1;
                break;
            }
        }
    }
    if (!found) {
        fprintf(stderr, "vk_presenter: vkGetPhysicalDeviceSurfaceSupportKHR found no graphics/present queue\n");
        vk_presenter_destroy(p);
        return NULL;
    }

    float prio = 1.0f;
    VkDeviceQueueCreateInfo qci = {
        .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
        .queueFamilyIndex = p->queue_family,
        .queueCount = 1,
        .pQueuePriorities = &prio,
    };
    const char *dev_exts[] = {
        VK_KHR_SWAPCHAIN_EXTENSION_NAME,
        VK_KHR_EXTERNAL_MEMORY_EXTENSION_NAME,
        VK_KHR_EXTERNAL_MEMORY_FD_EXTENSION_NAME,
        VK_EXT_EXTERNAL_MEMORY_DMA_BUF_EXTENSION_NAME,
        VK_EXT_IMAGE_DRM_FORMAT_MODIFIER_EXTENSION_NAME,
        VK_KHR_SAMPLER_YCBCR_CONVERSION_EXTENSION_NAME,
        VK_KHR_BIND_MEMORY_2_EXTENSION_NAME,
        VK_KHR_GET_MEMORY_REQUIREMENTS_2_EXTENSION_NAME,
        VK_KHR_DEDICATED_ALLOCATION_EXTENSION_NAME,
        VK_KHR_MAINTENANCE_1_EXTENSION_NAME,
    };
    VkPhysicalDeviceSamplerYcbcrConversionFeatures ycbcr_feat = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SAMPLER_YCBCR_CONVERSION_FEATURES,
        .samplerYcbcrConversion = VK_TRUE,
    };
    VkDeviceCreateInfo dci = {
        .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
        .pNext = &ycbcr_feat,
        .queueCreateInfoCount = 1,
        .pQueueCreateInfos = &qci,
        .enabledExtensionCount = (uint32_t)(sizeof(dev_exts) / sizeof(dev_exts[0])),
        .ppEnabledExtensionNames = dev_exts,
    };
    VkResult dev_res = vkCreateDevice(p->phys, &dci, NULL, &p->device);
    if (dev_res != VK_SUCCESS) {
        fprintf(stderr, "vk_presenter: vkCreateDevice failed: %d\n", dev_res);
        vk_presenter_destroy(p);
        return NULL;
    }
    vkGetDeviceQueue(p->device, p->queue_family, 0, &p->queue);
    p->pfn_get_mem_fd_props = (PFN_vkGetMemoryFdPropertiesKHR)vkGetDeviceProcAddr(p->device, "vkGetMemoryFdPropertiesKHR");
    if (!p->pfn_get_mem_fd_props) {
        fprintf(stderr, "vk_presenter: vkGetMemoryFdPropertiesKHR missing\n");
        vk_presenter_destroy(p);
        return NULL;
    }

    if (create_swapchain(p, width, height) != 0) {
        fprintf(stderr, "vk_presenter: create_swapchain failed\n");
        vk_presenter_destroy(p);
        return NULL;
    }
    if (create_pipeline(p) != 0) {
        fprintf(stderr, "vk_presenter: create_pipeline failed\n");
        vk_presenter_destroy(p);
        return NULL;
    }

    VkCommandPoolCreateInfo cpci = {
        .sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
        .flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
        .queueFamilyIndex = p->queue_family,
    };
    if (!VK_OK(vkCreateCommandPool(p->device, &cpci, NULL, &p->cmd_pool))) goto fail;
    VkCommandBufferAllocateInfo cbai = {
        .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
        .commandPool = p->cmd_pool,
        .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY,
        .commandBufferCount = 1,
    };
    if (!VK_OK(vkAllocateCommandBuffers(p->device, &cbai, &p->cmd_buf))) goto fail;

    VkSemaphoreCreateInfo smci = { .sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO };
    VkFenceCreateInfo fci = { .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO };
    if (!VK_OK(vkCreateSemaphore(p->device, &smci, NULL, &p->sem_acquire)) ||
        !VK_OK(vkCreateSemaphore(p->device, &smci, NULL, &p->sem_present)) ||
        !VK_OK(vkCreateFence(p->device, &fci, NULL, &p->fence))) goto fail;

    return p;

fail:
    vk_presenter_destroy(p);
    return NULL;
}

void vk_presenter_resize(void *ptr, uint32_t width, uint32_t height) {
    VkPresenter *p = (VkPresenter *)ptr;
    if (!p || width == 0 || height == 0) return;
    vkDeviceWaitIdle(p->device);
    destroy_swapchain(p);
    if (create_swapchain(p, width, height) != 0) destroy_swapchain(p);
}

int vk_presenter_present_dmabuf(void *ptr, AVFrame *drm_frame,
                                float x_ndc, float y_ndc, float w_ndc, float h_ndc) {
    VkPresenter *p = (VkPresenter *)ptr;
    if (!p || !p->swapchain || !drm_frame || !drm_frame->data[0]) return -1;
    AVDRMFrameDescriptor *desc = (AVDRMFrameDescriptor *)drm_frame->data[0];
    if (desc->nb_objects < 1) {
        return -1;
    }
    VkSubresourceLayout plane_layouts[2];
    if (desc->nb_layers == 1 && desc->layers[0].nb_planes == 2) {
        plane_layouts[0] = (VkSubresourceLayout){
            .offset = (VkDeviceSize)desc->layers[0].planes[0].offset,
            .rowPitch = (VkDeviceSize)desc->layers[0].planes[0].pitch,
        };
        plane_layouts[1] = (VkSubresourceLayout){
            .offset = (VkDeviceSize)desc->layers[0].planes[1].offset,
            .rowPitch = (VkDeviceSize)desc->layers[0].planes[1].pitch,
        };
    } else if (desc->nb_layers >= 2 && desc->layers[0].nb_planes >= 1 && desc->layers[1].nb_planes >= 1) {
        plane_layouts[0] = (VkSubresourceLayout){
            .offset = (VkDeviceSize)desc->layers[0].planes[0].offset,
            .rowPitch = (VkDeviceSize)desc->layers[0].planes[0].pitch,
        };
        plane_layouts[1] = (VkSubresourceLayout){
            .offset = (VkDeviceSize)desc->layers[1].planes[0].offset,
            .rowPitch = (VkDeviceSize)desc->layers[1].planes[0].pitch,
        };
    } else {
        return -1;
    }

    int obj_fd = desc->objects[0].fd;
    uint64_t mod = desc->objects[0].format_modifier;

    VkImageDrmFormatModifierExplicitCreateInfoEXT mod_ci = {
        .sType = VK_STRUCTURE_TYPE_IMAGE_DRM_FORMAT_MODIFIER_EXPLICIT_CREATE_INFO_EXT,
        .drmFormatModifier = mod,
        .drmFormatModifierPlaneCount = 2,
        .pPlaneLayouts = plane_layouts,
    };
    VkExternalMemoryImageCreateInfo ext_ci = {
        .sType = VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO,
        .pNext = &mod_ci,
        .handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
    };
    VkImageCreateInfo ici = {
        .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
        .pNext = &ext_ci,
        .imageType = VK_IMAGE_TYPE_2D,
        .format = VK_FORMAT_G8_B8R8_2PLANE_420_UNORM,
        .extent = { (uint32_t)drm_frame->width, (uint32_t)drm_frame->height, 1 },
        .mipLevels = 1,
        .arrayLayers = 1,
        .samples = VK_SAMPLE_COUNT_1_BIT,
        .tiling = VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT,
        .usage = VK_IMAGE_USAGE_SAMPLED_BIT,
        .sharingMode = VK_SHARING_MODE_EXCLUSIVE,
        .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
    };
    VkImage src_img = VK_NULL_HANDLE;
    VkResult img_res = vkCreateImage(p->device, &ici, NULL, &src_img);
    if (img_res != VK_SUCCESS) {
        fprintf(stderr, "vk_presenter: vkCreateImage failed: %d\n", img_res);
        return -1;
    }

    VkMemoryRequirements mem_req;
    vkGetImageMemoryRequirements(p->device, src_img, &mem_req);

    VkMemoryFdPropertiesKHR fd_props = { .sType = VK_STRUCTURE_TYPE_MEMORY_FD_PROPERTIES_KHR };
    if (p->pfn_get_mem_fd_props(p->device, VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT, obj_fd, &fd_props) != VK_SUCCESS) {
        vkDestroyImage(p->device, src_img, NULL);
        return -1;
    }
    int mem_type = find_mem_type(p, mem_req.memoryTypeBits & fd_props.memoryTypeBits, 0);
    if (mem_type < 0) {
        vkDestroyImage(p->device, src_img, NULL);
        return -1;
    }

    int dup_fd = dup(obj_fd);
    if (dup_fd < 0) {
        vkDestroyImage(p->device, src_img, NULL);
        return -1;
    }

    VkMemoryDedicatedAllocateInfo ded_ai = {
        .sType = VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO,
        .image = src_img,
    };
    VkImportMemoryFdInfoKHR imp_fi = {
        .sType = VK_STRUCTURE_TYPE_IMPORT_MEMORY_FD_INFO_KHR,
        .pNext = &ded_ai,
        .handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
        .fd = dup_fd,
    };
    VkMemoryAllocateInfo mai = {
        .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
        .pNext = &imp_fi,
        .allocationSize = mem_req.size,
        .memoryTypeIndex = (uint32_t)mem_type,
    };
    VkDeviceMemory src_mem = VK_NULL_HANDLE;
    if (vkAllocateMemory(p->device, &mai, NULL, &src_mem) != VK_SUCCESS) {
        close(dup_fd);
        vkDestroyImage(p->device, src_img, NULL);
        return -1;
    }
    if (vkBindImageMemory(p->device, src_img, src_mem, 0) != VK_SUCCESS) {
        vkFreeMemory(p->device, src_mem, NULL);
        vkDestroyImage(p->device, src_img, NULL);
        return -1;
    }

    VkSamplerYcbcrConversionInfo yinfo = {
        .sType = VK_STRUCTURE_TYPE_SAMPLER_YCBCR_CONVERSION_INFO,
        .conversion = p->ycbcr_conv,
    };
    VkImageViewCreateInfo ivci = {
        .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
        .pNext = &yinfo,
        .image = src_img,
        .viewType = VK_IMAGE_VIEW_TYPE_2D,
        .format = VK_FORMAT_G8_B8R8_2PLANE_420_UNORM,
        .subresourceRange = {
            .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT,
            .baseMipLevel = 0,
            .levelCount = 1,
            .baseArrayLayer = 0,
            .layerCount = 1,
        },
    };
    VkImageView src_view = VK_NULL_HANDLE;
    if (vkCreateImageView(p->device, &ivci, NULL, &src_view) != VK_SUCCESS) {
        vkFreeMemory(p->device, src_mem, NULL);
        vkDestroyImage(p->device, src_img, NULL);
        return -1;
    }

    uint32_t img_idx = 0;
    VkResult acq = vkAcquireNextImageKHR(p->device, p->swapchain, UINT64_MAX, p->sem_acquire, VK_NULL_HANDLE, &img_idx);
    if (acq == VK_ERROR_OUT_OF_DATE_KHR) {
        vk_presenter_resize(p, p->swap_extent.width, p->swap_extent.height);
        acq = vkAcquireNextImageKHR(p->device, p->swapchain, UINT64_MAX, p->sem_acquire, VK_NULL_HANDLE, &img_idx);
    }
    if (acq != VK_SUCCESS && acq != VK_SUBOPTIMAL_KHR) {
        vkDestroyImageView(p->device, src_view, NULL);
        vkFreeMemory(p->device, src_mem, NULL);
        vkDestroyImage(p->device, src_img, NULL);
        return -1;
    }

    VkDescriptorImageInfo dii = {
        .sampler = p->ycbcr_sampler,
        .imageView = src_view,
        .imageLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
    };
    VkWriteDescriptorSet wds = {
        .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
        .dstSet = p->desc_set,
        .dstBinding = 0,
        .descriptorCount = 1,
        .descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
        .pImageInfo = &dii,
    };
    vkUpdateDescriptorSets(p->device, 1, &wds, 0, NULL);

    vkResetCommandBuffer(p->cmd_buf, 0);
    VkCommandBufferBeginInfo cbbi = {
        .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
        .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
    };
    vkBeginCommandBuffer(p->cmd_buf, &cbbi);

    VkImageMemoryBarrier bar = {
        .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
        .srcAccessMask = 0,
        .dstAccessMask = VK_ACCESS_SHADER_READ_BIT,
        .oldLayout = VK_IMAGE_LAYOUT_UNDEFINED,
        .newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
        .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
        .image = src_img,
        .subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 },
    };
    vkCmdPipelineBarrier(
        p->cmd_buf,
        VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT,
        VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
        0, 0, NULL, 0, NULL, 1, &bar
    );

    VkClearValue clear_val = { .color = { .float32 = { 0.0f, 0.0f, 0.0f, 1.0f } } };
    VkRenderPassBeginInfo rpbi = {
        .sType = VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO,
        .renderPass = p->render_pass,
        .framebuffer = p->swap_fbs[img_idx],
        .renderArea = { { 0, 0 }, p->swap_extent },
        .clearValueCount = 1,
        .pClearValues = &clear_val,
    };
    vkCmdBeginRenderPass(p->cmd_buf, &rpbi, VK_SUBPASS_CONTENTS_INLINE);

    VkViewport vp = { 0.0f, 0.0f, (float)p->swap_extent.width, (float)p->swap_extent.height, 0.0f, 1.0f };
    VkRect2D sc = { { 0, 0 }, p->swap_extent };
    vkCmdSetViewport(p->cmd_buf, 0, 1, &vp);
    vkCmdSetScissor(p->cmd_buf, 0, 1, &sc);
    vkCmdBindPipeline(p->cmd_buf, VK_PIPELINE_BIND_POINT_GRAPHICS, p->pipeline);
    vkCmdBindDescriptorSets(p->cmd_buf, VK_PIPELINE_BIND_POINT_GRAPHICS, p->pipe_layout, 0, 1, &p->desc_set, 0, NULL);
    float rect[4] = { x_ndc, y_ndc, w_ndc, h_ndc };
    vkCmdPushConstants(p->cmd_buf, p->pipe_layout, VK_SHADER_STAGE_VERTEX_BIT, 0, sizeof(rect), rect);
    vkCmdDraw(p->cmd_buf, 6, 1, 0, 0);

    vkCmdEndRenderPass(p->cmd_buf);
    vkEndCommandBuffer(p->cmd_buf);

    VkPipelineStageFlags wait_stage = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
    VkSubmitInfo si = {
        .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO,
        .waitSemaphoreCount = 1,
        .pWaitSemaphores = &p->sem_acquire,
        .pWaitDstStageMask = &wait_stage,
        .commandBufferCount = 1,
        .pCommandBuffers = &p->cmd_buf,
        .signalSemaphoreCount = 1,
        .pSignalSemaphores = &p->sem_present,
    };
    vkResetFences(p->device, 1, &p->fence);
    vkQueueSubmit(p->queue, 1, &si, p->fence);

    VkPresentInfoKHR pi = {
        .sType = VK_STRUCTURE_TYPE_PRESENT_INFO_KHR,
        .waitSemaphoreCount = 1,
        .pWaitSemaphores = &p->sem_present,
        .swapchainCount = 1,
        .pSwapchains = &p->swapchain,
        .pImageIndices = &img_idx,
    };
    VkResult pres = vkQueuePresentKHR(p->queue, &pi);
    vkWaitForFences(p->device, 1, &p->fence, VK_TRUE, UINT64_MAX);

    vkDestroyImageView(p->device, src_view, NULL);
    vkFreeMemory(p->device, src_mem, NULL);
    vkDestroyImage(p->device, src_img, NULL);

    if (pres == VK_ERROR_OUT_OF_DATE_KHR || pres == VK_SUBOPTIMAL_KHR) {
        vk_presenter_resize(p, p->swap_extent.width, p->swap_extent.height);
    }
    return 0;
}
