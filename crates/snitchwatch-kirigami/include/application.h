#pragma once

#include "cxx-qt-lib/qcoreapplication.h"
#include "rust/cxx.h"
#include <QtCore/QTimer>
#include <QtGui/QGuiApplication>
#include <QtWidgets/QApplication>
#include <QtWidgets/QWidget>
#include <chrono>
#include <memory>

namespace snitchwatch {

inline std::unique_ptr<QGuiApplication>
newWidgetApplication(const QVector<QByteArray>& args)
{
    // Qt retains argc/argv, so transfer their owner to the application only
    // after construction succeeds. QObject's virtual destructor retains the
    // QApplication subclass when Rust owns the QGuiApplication base pointer.
    auto argsData = std::make_unique<rust::cxxqtlib1::ApplicationArgsData>(args);
    auto app = std::make_unique<QApplication>(argsData->size(), argsData->data());
    argsData->setParent(app.get());
    argsData.release();
    return app;
}

inline void startGuiLagTimer(QGuiApplication& app, rust::Fn<void(std::uint64_t)> report)
{
    using Clock = std::chrono::steady_clock;
    const auto period = std::chrono::milliseconds(100);
    auto* timer = new QTimer(&app);
    timer->setTimerType(Qt::PreciseTimer);
    timer->setSingleShot(true);
    timer->setInterval(period);
    QObject::connect(timer, &QTimer::timeout, timer,
        [timer, report, period, due = Clock::now() + period]() mutable {
            const auto now = Clock::now();
            if (now >= due) {
                const auto ns = std::chrono::duration_cast<std::chrono::nanoseconds>(now - due);
                report(static_cast<std::uint64_t>(ns.count()));
            }
            due = Clock::now() + period;
            timer->start();
        });
    timer->start();
}

// A behavioral regression probe: QGuiApplication alone aborts on QWidget.
inline bool widgetApplicationSmoke(const QGuiApplication& app)
{
    if (qobject_cast<const QApplication*>(&app) == nullptr ||
        QCoreApplication::instance() != &app ||
        !QCoreApplication::arguments().contains(QStringLiteral("--snitchwatch-argv-lifetime-probe"))) {
        return false;
    }
    QWidget widget;
    widget.setObjectName(QStringLiteral("snitchwatch-application-probe"));
    return widget.objectName() == QStringLiteral("snitchwatch-application-probe");
}

} // namespace snitchwatch
