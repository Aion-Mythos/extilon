// SPDX-License-Identifier: GPL-3.0-or-later
#include "desktop.h"

#include <QtCore/QUrl>
#include <QtGui/QClipboard>
#include <QtGui/QDesktopServices>
#include <QtGui/QGuiApplication>
#include <QtGui/QSurfaceFormat>
#include <QtQuick/QQuickWindow>

#include <algorithm>
#include <array>
#include <dlfcn.h>
#include <vulkan/vulkan.h>

// Asks Vulkan directly, because Qt can only do that after its own start.
static bool find_vulkan()
{
    // Loaded by hand, so that Extilon also starts on a system without Vulkan.
    void *library = dlopen("libvulkan.so.1", RTLD_NOW);
    if (!library)
        return false;
    const auto create = reinterpret_cast<PFN_vkCreateInstance>(dlsym(library, "vkCreateInstance"));
    const auto list = reinterpret_cast<PFN_vkEnumeratePhysicalDevices>(
        dlsym(library, "vkEnumeratePhysicalDevices"));
    const auto describe = reinterpret_cast<PFN_vkGetPhysicalDeviceProperties>(
        dlsym(library, "vkGetPhysicalDeviceProperties"));

    VkInstanceCreateInfo info{};
    info.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO;
    VkInstance instance;
    if (!create || !list || !describe || create(&info, nullptr, &instance) != VK_SUCCESS)
        return false;
    // The instance is kept, or the driver would be unloaded and Qt would have
    // to load it again.
    std::array<VkPhysicalDevice, 8> devices;
    uint32_t count = devices.size();
    if (list(instance, &count, devices.data()) < 0)
        return false;
    return std::any_of(devices.begin(), devices.begin() + count, [&](VkPhysicalDevice device) {
        VkPhysicalDeviceProperties properties;
        describe(device, &properties);
        // This type is a driver that draws with the processor.
        return properties.deviceType != VK_PHYSICAL_DEVICE_TYPE_CPU;
    });
}

bool has_vulkan()
{
    static const bool found = find_vulkan();
    return found;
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

void open_url(const QString &url)
{
    QDesktopServices::openUrl(QUrl(url, QUrl::StrictMode));
}
