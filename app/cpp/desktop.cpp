// SPDX-License-Identifier: GPL-3.0-or-later
#include "desktop.h"

#include <QtCore/QSysInfo>
#include <QtCore/QUrl>
#include <QtGui/QClipboard>
#include <QtGui/QDesktopServices>
#include <QtGui/QGuiApplication>
#include <QtGui/QSurfaceFormat>
#include <QtGui/QVulkanInstance>
#include <QtQuick/QQuickGraphicsDevice>
#include <QtQuick/QQuickWindow>

#include <array>
#include <dlfcn.h>
#include <vulkan/vulkan.h>

namespace {

// The graphics card, as far as it is known before Qt starts.
struct Card {
    // Loaded by hand, so that Extilon also starts on a system without Vulkan.
    void *library = nullptr;
    VkInstance instance = VK_NULL_HANDLE;
    VkPhysicalDevice device = VK_NULL_HANDLE;

    template <typename Function>
    Function function(const char *name) const
    {
        return reinterpret_cast<Function>(dlsym(library, name));
    }
};

// Looks for a card that Vulkan can use. `device` stays empty if there is none.
Card find_card()
{
    Card card;
    card.library = dlopen("libvulkan.so.1", RTLD_NOW);
    if (!card.library)
        return card;
    const auto create = card.function<PFN_vkCreateInstance>("vkCreateInstance");
    const auto list = card.function<PFN_vkEnumeratePhysicalDevices>("vkEnumeratePhysicalDevices");
    const auto describe =
        card.function<PFN_vkGetPhysicalDeviceProperties>("vkGetPhysicalDeviceProperties");

    static const char *extensions[] = {"VK_KHR_surface", "VK_KHR_wayland_surface"};
    VkInstanceCreateInfo info{};
    info.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO;
    info.enabledExtensionCount = 2;
    info.ppEnabledExtensionNames = extensions;
    if (!create || !list || !describe || create(&info, nullptr, &card.instance) != VK_SUCCESS)
        return card;
    std::array<VkPhysicalDevice, 8> devices;
    uint32_t count = devices.size();
    if (list(card.instance, &count, devices.data()) < 0)
        return card;
    for (uint32_t i = 0; i < count && !card.device; i++) {
        VkPhysicalDeviceProperties properties;
        describe(devices[i], &properties);
        // This type is a driver that draws with the processor.
        if (properties.deviceType != VK_PHYSICAL_DEVICE_TYPE_CPU)
            card.device = devices[i];
    }
    return card;
}

const Card &card()
{
    static const Card found = find_card();
    return found;
}

// A connection to the card, and the kind of queue that takes drawing commands.
struct Connection {
    VkDevice device = VK_NULL_HANDLE;
    uint32_t family = 0;
};

// Opens the card the way Qt does for Vulkan 1.0, because Qt cannot ask later
// what is switched on, and assumes this.
Connection open_card()
{
    Connection result;
    if (!card().device)
        return result;
    const auto queues = card().function<PFN_vkGetPhysicalDeviceQueueFamilyProperties>(
        "vkGetPhysicalDeviceQueueFamilyProperties");
    const auto list_features =
        card().function<PFN_vkGetPhysicalDeviceFeatures>("vkGetPhysicalDeviceFeatures");
    const auto create = card().function<PFN_vkCreateDevice>("vkCreateDevice");

    std::array<VkQueueFamilyProperties, 16> families;
    uint32_t count = families.size();
    queues(card().device, &count, families.data());
    const VkQueueFlags wanted = VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT;
    while (result.family < count && (families[result.family].queueFlags & wanted) != wanted)
        result.family++;
    if (result.family == count)
        return result;

    VkPhysicalDeviceFeatures features;
    list_features(card().device, &features);
    // Extra checks in the driver that cost speed.
    features.robustBufferAccess = VK_FALSE;

    const float priority = 0;
    VkDeviceQueueCreateInfo queue{};
    queue.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO;
    queue.queueFamilyIndex = result.family;
    queue.queueCount = 1;
    queue.pQueuePriorities = &priority;
    static const char *extensions[] = {"VK_KHR_swapchain"};
    VkDeviceCreateInfo info{};
    info.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO;
    info.queueCreateInfoCount = 1;
    info.pQueueCreateInfos = &queue;
    info.enabledExtensionCount = 1;
    info.ppEnabledExtensionNames = extensions;
    info.pEnabledFeatures = &features;
    if (create(card().device, &info, nullptr, &result.device) != VK_SUCCESS)
        result.device = VK_NULL_HANDLE;
    return result;
}

const Connection &connection()
{
    static const Connection opened = open_card();
    return opened;
}

} // namespace

bool has_vulkan()
{
    return card().device != VK_NULL_HANDLE;
}

void warm_up_graphics()
{
    // Whoever chooses another backend has no use for this.
    if (qEnvironmentVariableIsEmpty("QSG_RHI_BACKEND"))
        connection();
}

void share_graphics()
{
    if (QQuickWindow::graphicsApi() != QSGRendererInterface::Vulkan || !connection().device
        || !QGuiApplication::platformName().startsWith("wayland"))
        return;
    // Used until the very end, so it is never destroyed.
    static auto *instance = new QVulkanInstance;
    instance->setVkInstance(card().instance);
    if (!instance->create())
        return;
    for (QWindow *each : QGuiApplication::topLevelWindows()) {
        auto *window = qobject_cast<QQuickWindow *>(each);
        const auto &[device, family] = connection();
        if (!window)
            continue;
        window->setVulkanInstance(instance);
        // Otherwise Qt opens a card itself, which only takes longer.
        if (!instance->supportsPresent(card().device, family, window))
            continue;
        window->setGraphicsDevice(
            QQuickGraphicsDevice::fromDeviceObjects(card().device, device, int(family)));
        // If the card crashes, this connection is dead and Qt has to open a
        // new one, so it must not find this one again.
        QObject::connect(
            window, &QQuickWindow::sceneGraphInitialized, window,
            [window] { window->setGraphicsDevice(QQuickGraphicsDevice()); },
            Qt::ConnectionType(Qt::DirectConnection | Qt::SingleShotConnection));
    }
}

std::unique_ptr<QGuiApplication> new_application()
{
    // Without a wish, the driver may choose 16 bits per pixel, which visibly
    // changes dark backgrounds.
    QSurfaceFormat format = QSurfaceFormat::defaultFormat();
    format.setRedBufferSize(8);
    format.setGreenBufferSize(8);
    format.setBlueBufferSize(8);
    QSurfaceFormat::setDefaultFormat(format);

    // Themes like qt6ct or qtengine style dialogs, icons and widgets. Extilon
    // has none of those, and loading one can take a quarter of the start.
    // "generic" is the plain theme inside Qt. Setting the environment variable
    // instead would also change the programs in the terminal.
    static char name[] = "extilon", option[] = "-platformtheme", theme[] = "generic";
    static char *arguments[] = {name, option, theme, nullptr};
    static int count = 3;
    auto application = std::make_unique<QGuiApplication>(count, arguments);

    // Mesa's Vulkan drivers start faster than its OpenGL drivers and use less
    // memory. QSG_RHI_BACKEND=opengl still selects OpenGL.
    if (qEnvironmentVariableIsEmpty("QSG_RHI_BACKEND") && has_vulkan())
        QQuickWindow::setGraphicsApi(QSGRendererInterface::Vulkan);
    return application;
}

static QClipboard::Mode mode(bool primary)
{
    return primary ? QClipboard::Selection : QClipboard::Clipboard;
}

void set_clipboard(const QString &text, bool primary)
{
    QGuiApplication::clipboard()->setText(text, mode(primary));
}

QString clipboard(bool primary)
{
    return QGuiApplication::clipboard()->text(mode(primary));
}

int open_link(const QString &address)
{
    const QUrl url(address, QUrl::StrictMode);
    const QString scheme = url.scheme().toLower();
    if (!url.isValid()) {
        return 1;
    }
    // Anything else could start a program that the user did not expect, such
    // as a custom handler, from text that any program can print.
    if (scheme == QLatin1String("file")) {
        // A file link from another computer, as over ssh, would open the
        // wrong file or none here.
        const QString host = url.host();
        if (!host.isEmpty() && host != QLatin1String("localhost")
            && host != QSysInfo::machineHostName()) {
            return 1;
        }
    } else if (scheme != QLatin1String("http") && scheme != QLatin1String("https")
               && scheme != QLatin1String("mailto")) {
        return 1;
    }
    return QDesktopServices::openUrl(url) ? 0 : 2;
}
