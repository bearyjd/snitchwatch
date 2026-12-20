#pragma once

#include <QtCore/QString>
#include <QtCore/QtGlobal>
#include <QtCore/QUrl>
#include <QtGui/QDesktopServices>

#if __has_include(<KF6/Kirigami/Platform/kirigamiplatform_version.h>)
#include <KF6/Kirigami/Platform/kirigamiplatform_version.h>
#endif

namespace snitchwatch {

// The Qt version the process is running against (not the one built with).
inline QString qtRuntimeVersion()
{
    return QString::fromLatin1(qVersion());
}

inline QString kf6BuildVersion()
{
#ifdef KIRIGAMIPLATFORM_VERSION_STRING
    return QString::fromLatin1(KIRIGAMIPLATFORM_VERSION_STRING);
#else
    return {};
#endif
}

inline bool openLocalFolder(const QString& path)
{
    if (!path.startsWith(u'/') || path.startsWith(QStringLiteral("//")))
        return false;
    const auto url = QUrl::fromLocalFile(path);
    return url.isLocalFile() && url.host().isEmpty() && QDesktopServices::openUrl(url);
}

} // namespace snitchwatch
