//! Installation de paquets au niveau serveur : `tools.packages` arrive dans la politique
//! d'approbation, une installation est refusée (`deny`, défaut) ou posée en carte (`approve`) sans
//! que yolo, `approvals.mode: off`, la liste blanche ni « toujours » la sautent ; l'installation
//! système est refusée au plancher. Voir docs/fr/contributing/security/threat-model-network-packages.md.
#![cfg(unix)]

mod support;

use neo_core::{
    approval::packages::PackagesMode, ApprovalDecision, ApprovalMode, ApprovalSpec, CronMode,
    PolicyRefusal,
};
use support::*;

fn spec(cmd: &str) -> ApprovalSpec {
    ApprovalSpec {
        command: cmd.into(),
        description: "x".into(),
        pattern_key: format!("shell_exec:{cmd}"),
        allow_session: true,
        allow_permanent: true,
        tainted_by: Vec::new(),
    }
}

async fn boot(
    routes: Vec<(&str, Vec<neo_testkit::Scripted>)>,
    tune: impl FnOnce(&mut neo_store::config::Config),
) -> Srv {
    start_with(routes, tune).await
}

const PIP: &str = "pip install requests";

#[tokio::test]
async fn default_refuses_workspace_installs_and_system_installs() {
    let srv = boot(vec![], |_| {}).await;
    let i = srv.state.sessions.interaction.clone();
    assert_eq!(
        i.gate("s", &spec(PIP)),
        Some(ApprovalDecision::Refused(PolicyRefusal::PackagesDisabled))
    );
    assert_eq!(
        i.gate("s", &spec("apt-get install -y curl")),
        Some(ApprovalDecision::Refused(PolicyRefusal::SystemPackages))
    );
    // Une commande ordinaire n'est pas touchée : la carte historique.
    assert_eq!(i.gate("s", &spec("ls -la")), None);
}

#[tokio::test]
async fn yolo_and_off_mode_do_not_skip_the_package_decision() {
    for mode in [ApprovalMode::Manual, ApprovalMode::Smart, ApprovalMode::Off] {
        let srv = boot(vec![], move |c| {
            c.approvals.mode = mode;
            c.tools.packages = PackagesMode::Deny;
        })
        .await;
        let i = srv.state.sessions.interaction.clone();
        srv.state.sessions.registry.set_yolo("s", true);
        assert_eq!(
            i.gate("s", &spec(PIP)),
            Some(ApprovalDecision::Refused(PolicyRefusal::PackagesDisabled)),
            "{mode:?}"
        );
        assert_eq!(
            i.gate("s", &spec("pip install --user requests")),
            Some(ApprovalDecision::Refused(PolicyRefusal::SystemPackages)),
            "{mode:?}"
        );
    }
}

fn approve(c: &mut neo_store::config::Config, mode: ApprovalMode) {
    c.approvals.mode = mode;
    c.tools.packages = PackagesMode::Approve;
    c.tools.network.mode = neo_core::netpolicy::NetMode::Open;
}

#[tokio::test]
async fn approve_asks_a_card_every_time() {
    for mode in [ApprovalMode::Manual, ApprovalMode::Smart, ApprovalMode::Off] {
        let srv = boot(vec![], move |c| {
            approve(c, mode);
            c.approvals.allow = vec![PIP.into(), "npm *".into()];
        })
        .await;
        let i = srv.state.sessions.interaction.clone();
        srv.state.sessions.registry.set_yolo("s", true);
        // Pas de décision sans carte : yolo, mode off et liste blanche n'y changent rien.
        assert_eq!(i.gate("s", &spec(PIP)), None, "{mode:?}");
        assert_eq!(i.gate("s", &spec("npm install left-pad")), None, "{mode:?}");
        // « Toujours » mémorisé (tools.allow.always) ne dispense pas non plus de la carte.
        i.allow_always([format!("shell_exec:{PIP}")]);
        assert!(i.is_always(&format!("shell_exec:{PIP}")));
        assert!(!i.always_applies(&spec(PIP)));
        assert!(i.always_applies(&spec("ls -la")));
        // Le système reste refusé au plancher.
        assert_eq!(
            i.gate("s", &spec("apt install curl")),
            Some(ApprovalDecision::Refused(PolicyRefusal::SystemPackages)),
            "{mode:?}"
        );
    }
}

#[tokio::test]
async fn approve_in_a_background_run_is_refused_whatever_cron_mode_says() {
    for cron in [CronMode::Card, CronMode::Deny, CronMode::Approve] {
        let srv = boot(vec![], move |c| {
            approve(c, ApprovalMode::Off);
            c.approvals.cron_mode = cron;
        })
        .await;
        let i = srv.state.sessions.interaction.clone();
        let _g = i.mark_unattended("cron-session");
        assert_eq!(
            i.gate("cron-session", &spec(PIP)),
            Some(ApprovalDecision::Refused(PolicyRefusal::UnattendedInstall)),
            "{cron:?}"
        );
    }
}
