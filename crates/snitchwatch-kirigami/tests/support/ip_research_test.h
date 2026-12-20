#pragma once
#include "snitchwatch-kirigami/src/ip_research_model.cxxqt.h"
#include "ip_research_source.h"
#include <thread>

namespace snitchwatch::test {
inline std::unique_ptr<ConnectionsModel> newResearchConnections() {
    return std::make_unique<ConnectionsModel>();
}
inline std::unique_ptr<IpResearchModel> newResearchModel(ConnectionsModel &source) {
    auto model = std::make_unique<IpResearchModel>();
    model->attachConnections(&source);
    return model;
}
inline std::unique_ptr<IpResearchModel> wrongResearchSource() {
    QObject wrong;
    auto model = std::make_unique<IpResearchModel>();
    model->attachConnections(&wrong);
    return model;
}
inline bool researchOffThreadRefused(const ResearchSource &source) {
    bool refused = false;
    std::thread worker([&]() {
        refused = !source.readable() && source.session().isEmpty()
            && source.details(QStringLiteral("7:1")).isEmpty();
    });
    worker.join();
    return refused;
}
inline void researchProjectionChanges(ConnectionsModel &source) {
    source.setFilterQuery(QStringLiteral("8.8.8.8"));
    source.setNeedsAttention(true);
    source.setNeedsAttention(false);
    source.setGroupedMode(false);
    source.setFilterQuery(QString{});
    source.setGroupedMode(true);
}
}
