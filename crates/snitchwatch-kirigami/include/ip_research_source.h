#pragma once

#include <QPointer>
#include <QThread>
#include <QJsonDocument>
#include <QJsonObject>
#include <cstdint>
#include <limits>
#include <memory>
#include "snitchwatch-kirigami/src/connections_model.cxxqt.h"

namespace snitchwatch {
// Never retain an unguarded QObject pointer across a QML callback. The source
// must be the actual ConnectionsModel, and reads stay on its owning thread.
class ResearchSource : public QObject {
public:
    explicit ResearchSource(QObject *object)
        : source_(qobject_cast<ConnectionsModel *>(object)) {
        if (!readable()) {
            source_.clear();
            return;
        }
        // Grouped traffic and filter changes reset the projection without
        // replacing the watched connection. Check its stored identity only
        // after the reset has finished; unrelated traffic must keep previews.
        const auto checkTarget = [this]() {
            if (!selected_id_.isEmpty()
                && (selected_ip_ != selectedIp() || selected_session_ != session()))
                invalidate();
        };
        // QObject context ownership disconnects these callbacks on destruction.
        // Retain invalidation across a later reinsertion or change back.
        connect(source_.data(), &ConnectionsModel::researchRowInvalidated, this,
            [this](const QString &id) {
                if (!selected_id_.isEmpty() && (id.isEmpty() || id == selected_id_))
                    invalidate();
            });
        connect(source_.data(), &QAbstractItemModel::modelReset, this, checkTarget);
        connect(source_.data(), &QAbstractItemModel::rowsRemoved, this, checkTarget);
        connect(source_.data(), &QAbstractItemModel::dataChanged, this, checkTarget);
    }

    QString details(const QString &id) const {
        return readable() ? source_->rowDetailsJson(id) : QString{};
    }

    QString session() const {
        return readable() ? source_->currentSourceSession() : QString{};
    }

    bool readable() const {
        return source_ && source_->thread() == QThread::currentThread()
            && revision_ != std::numeric_limits<std::uint64_t>::max();
    }

    std::uint64_t revision() const { return revision_; }

    void flush() {
        if (readable()) source_->flushResearchUpdates();
    }

    void watch(const QString &id) {
        selected_id_ = id;
        selected_ip_ = selectedIp();
        selected_session_ = session();
    }

private:
    QPointer<ConnectionsModel> source_;
    std::uint64_t revision_ = 0;
    QString selected_id_;
    QString selected_ip_;
    QString selected_session_;

    QString selectedIp() const {
        return QJsonDocument::fromJson(details(selected_id_).toUtf8())
            .object().value(QStringLiteral("dstIp")).toString();
    }

    void invalidate() {
        if (revision_ != std::numeric_limits<std::uint64_t>::max())
            ++revision_;
    }
};

inline std::unique_ptr<ResearchSource> newResearchSource(QObject *object) {
    return std::make_unique<ResearchSource>(object);
}
} // namespace snitchwatch
