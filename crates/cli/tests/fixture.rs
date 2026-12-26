use codemap_cli::{indexer, report};
use codemap_core::store::Store;
use std::path::PathBuf;

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/mini-next")
}

fn indexed() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    let rep = indexer::index_project(&fixture(), &mut store).unwrap();
    assert!(rep.failed.is_empty(), "{:?}", rep.failed);
    store
}

#[test]
fn routes_of_fixture_app() {
    let out = report::routes(&indexed()).unwrap();
    println!("{out}");
    assert!(out.contains("App Router: app/"));
    assert!(out.contains("proxy.ts (proxy)"));
    for url in [
        "/ ",
        "/analysis",
        "/api/receipts",
        "/login",
        "/receipts/:id",
    ] {
        assert!(out.contains(url), "missing {url} in:\n{out}");
    }
    assert!(out.contains("{GET, POST}"));
    assert!(out.contains("loading app/analysis/loading.tsx"));
}

#[test]
fn show_resolves_alias_imports_across_files() {
    let out = report::show(&indexed(), "buildMonthlyData").unwrap();
    println!("{out}");
    assert!(out.contains("function buildMonthlyData"));
    assert!(out.contains("lib/analysis.ts:5-"));
    assert!(out.contains("app/analysis/page.tsx:2"));
}

#[test]
fn show_marks_client_components_and_type_only_imports() {
    let store = indexed();
    let out = report::show(&store, "AnalysisChart").unwrap();
    assert!(out.contains("[client]"));
    assert!(out.contains("app/analysis/page.tsx:1"));
    // `import type { MonthlyTotal }` still counts as an importer of the type.
    let out = report::show(&store, "MonthlyTotal").unwrap();
    assert!(out.contains("components/AnalysisChart.tsx:5"), "{out}");
}

#[test]
fn reindexing_is_incremental_and_detects_removals() {
    let dir = tempfile_copy();
    let mut store = Store::open_in_memory().unwrap();
    let first = indexer::index_project(&dir, &mut store).unwrap();
    assert!(first.reindexed > 5);
    let second = indexer::index_project(&dir, &mut store).unwrap();
    assert_eq!(
        second.reindexed, 0,
        "nothing changed, nothing should be re-parsed"
    );

    std::fs::write(dir.join("lib/db.ts"), "export const x = 1;\n").unwrap();
    let third = indexer::index_project(&dir, &mut store).unwrap();
    assert_eq!(third.reindexed, 1);

    std::fs::remove_file(dir.join("components/CustomTooltip.tsx")).unwrap();
    let fourth = indexer::index_project(&dir, &mut store).unwrap();
    assert_eq!(fourth.removed, 1);
    assert!(report::show(&store, "CustomTooltip")
        .unwrap()
        .contains("No symbol"));
}

fn tempfile_copy() -> PathBuf {
    let dst = std::env::temp_dir().join(format!("codemap-fixture-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dst);
    copy_dir(&fixture(), &dst);
    dst
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), target).unwrap();
        }
    }
}

#[test]
fn tree_shows_render_structure_of_a_component() {
    let out = report::tree(&indexed(), "AnalysisChart").unwrap();
    println!("{out}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines,
        vec![
            "AnalysisChart  components/AnalysisChart.tsx:7-16 [client]",
            "  BarChart  :9  -> recharts",
            "    XAxis  :10  -> recharts",
            "    YAxis  :11  -> recharts",
            "    Tooltip  :12  -> recharts",
            "      CustomTooltip  :12  (in content)  -> components/CustomTooltip.tsx",
            "    Bar  :13  -> recharts",
        ]
    );
}

#[test]
fn tree_only_contains_elements_owned_by_the_component() {
    let out = report::tree(&indexed(), "CustomTooltip").unwrap();
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines,
        vec![
            "CustomTooltip  components/CustomTooltip.tsx:1-4",
            "  div  :3"
        ]
    );
}

#[test]
fn usages_shows_where_components_are_used() {
    let out = report::usages(&indexed(), "CustomTooltip").unwrap();
    println!("{out}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines,
        vec![
            "CustomTooltip  components/CustomTooltip.tsx:1-4",
            "  AnalysisChart  components/AnalysisChart.tsx:12  (als Tooltip content)",
            "    AnalysisPage  app/analysis/page.tsx:7",
            "      Route /analysis"
        ]
    );
}

#[test]
fn props_shows_where_the_data_comes_from() {
    let out = report::props(&indexed(), "AnalysisChart").unwrap();
    println!("{out}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines,
        vec![
            "AnalysisChart  components/AnalysisChart.tsx:7-16",
            "  AnalysisPage  app/analysis/page.tsx:7",
            "    data={buildMonthlyData(receipts)}",
            "      buildMonthlyData  -> lib/analysis.ts",
            "      receipts = await getReceipts()",
            "        getReceipts  -> lib/db.ts",
        ]
    );
}

#[test]
fn flow_follows_components_across_files() {
    let out = report::flow(&indexed(), "/analysis").unwrap();
    println!("{out}");
    assert!(out.contains("Route /analysis"));
    assert!(out.contains("app/analysis/page.tsx"));
    assert!(out.contains("AnalysisChart  -> components/AnalysisChart.tsx"));
    assert!(out.contains("CustomTooltip  -> components/CustomTooltip.tsx"));
    assert!(out.contains("div"));
}

#[test]
fn follows_re_exports_and_namespace_components() {
    let dir = std::env::temp_dir().join(format!("codemap-barrel-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("app")).unwrap();
    std::fs::create_dir_all(dir.join("components")).unwrap();

    let write = |path: &str, code: &str| std::fs::write(dir.join(path), code).unwrap();
    write(
        "components/Card.tsx",
        "export function Card() { return <div />; }\n",
    );
    write("components/index.ts", "export * from \"./Card\";\n");
    write(
        "app/page.tsx",
        "import { Card } from \"../components\";\n\
         import * as UI from \"../components\";\n\
         export default function Home() { return <main><Card /><UI.Card /></main>; }\n",
    );

    let mut store = Store::open_in_memory().unwrap();
    indexer::index_project(&dir, &mut store).unwrap();

    let flow = report::flow(&store, "/").unwrap();
    println!("{flow}");
    assert!(flow.contains("Card  -> components/Card.tsx"));
    assert!(flow.contains("UI.Card  -> components/Card.tsx"));

    let usages = report::usages(&store, "Card").unwrap();
    println!("{usages}");
    assert_eq!(usages.matches("Home  app/page.tsx:3").count(), 2);

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn props_traces_local_variables() {
    let out = report::props(&indexed(), "AnalysisChart").unwrap();
    println!("{out}");
    assert!(out.contains("receipts = await getReceipts()"));
    assert!(out.contains("getReceipts  -> lib/db.ts"));
}

#[test]
fn explains_finds_and_traces_props_to_the_parent() {
    let dir = std::env::temp_dir().join(format!("codemap-find-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("app/analytics")).unwrap();
    std::fs::create_dir_all(dir.join("components")).unwrap();
    let write = |path: &str, code: &str| std::fs::write(dir.join(path), code).unwrap();
    write(
        "components/Graph.tsx",
        "/** Shared chart. */\nexport default function Graph({ ticks }) {\n  return <XAxis ticks={ticks} />;\n}\n",
    );
    write(
        "components/Series.tsx",
        "import Graph from \"./Graph\";\nexport function Series({ expenses }) {\n  const [period] = useState(\"month\");\n  const weekTicks = pick(expenses);\n  return <Graph ticks={weekTicks} />;\n}\n",
    );
    write(
        "app/analytics/page.tsx",
        "import { Series } from \"../../components/Series\";\nexport default function Page() {\n  const expenses = load();\n  return <Series expenses={expenses} />;\n}\n",
    );

    let mut store = Store::open_in_memory().unwrap();
    indexer::index_project(&dir, &mut store).unwrap();

    let explained = codemap_cli::explain::explain(&store, &dir, "Graph").unwrap();
    assert!(explained.contains("Shared chart."), "{explained}");
    assert!(explained.contains("Needed by Series"), "{explained}");

    let series = codemap_cli::explain::explain(&store, &dir, "Series").unwrap();
    assert!(series.contains("useState (line 3)"), "{series}");

    let found = codemap_cli::find::find(
        &store,
        &dir,
        "I want to adjust the x-axis ticks of the chart on the analytics page",
    )
    .unwrap();
    println!("{found}");
    assert!(found.contains("Searching only the page /analytics"));
    assert!(found.contains("components/Graph.tsx:3"));
    assert!(found.contains("variable weekTicks in Series"));

    let props = report::props(&store, "Series").unwrap();
    println!("{props}");
    assert!(props.contains("expenses = load()"), "{props}");
    let graph = report::props(&store, "Graph").unwrap();
    println!("{graph}");
    assert!(graph.contains("expenses <- Page"), "{graph}");

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn explains_why_a_function_exists() {
    let out = codemap_cli::explain::explain(&indexed(), &fixture(), "buildMonthlyData").unwrap();
    println!("{out}");
    assert!(out.contains("Needed by AnalysisPage"), "{out}");
    assert!(out.contains("passed to <AnalysisChart data>"), "{out}");
    assert!(out.contains("shown on page /analysis"), "{out}");
}

#[test]
fn notes_are_flagged_when_the_code_changes() {
    use codemap_cli::notes;
    let dir = std::env::temp_dir().join(format!("codemap-notes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("app")).unwrap();
    let write = |path: &str, code: &str| std::fs::write(dir.join(path), code).unwrap();
    write(
        "app/sum.ts",
        "export function sum(a, b) {\n  return a + b;\n}\n",
    );
    write(
        "app/page.tsx",
        "import { sum } from \"./sum\";\nexport default function Page() { return <p>{sum(1, 2)}</p>; }\n",
    );
    let mut store = Store::open_in_memory().unwrap();
    indexer::index_project(&dir, &mut store).unwrap();

    // Added from a usage site, stored on the definition.
    let added = notes::set(&store, &dir, "app/page.tsx", "sum", "Adds two prices.\n").unwrap();
    assert_eq!(added["file"], "app/sum.ts");
    assert_eq!(added["stale"], false);

    // Formatting alone is not a change.
    write(
        "app/sum.ts",
        "export function sum(a, b) {\n      return a + b;\n}\n",
    );
    indexer::index_project(&dir, &mut store).unwrap();
    assert_eq!(
        notes::get(&store, &dir, "app/sum.ts", "sum").unwrap()["stale"],
        false
    );

    write(
        "app/sum.ts",
        "export function sum(a, b) {\n  return a - b;\n}\n",
    );
    indexer::index_project(&dir, &mut store).unwrap();
    assert_eq!(
        notes::list(&store, &dir, "app/sum.ts").unwrap()[0]["stale"],
        true
    );

    let approved = notes::approve(&store, &dir, "app/sum.ts", "sum").unwrap();
    assert_eq!(approved["stale"], false);
    assert_eq!(approved["text"], "Adds two prices.");

    assert!(notes::set(&store, &dir, "app/sum.ts", "sum", "  ").is_err());
    let deleted = notes::delete(&store, &dir, "app/sum.ts", "sum").unwrap();
    assert!(deleted["text"].is_null());

    // A broken notes file must not be overwritten.
    write("codemap-notes.json", "<<<<<<< merge conflict");
    assert!(notes::set(&store, &dir, "app/sum.ts", "sum", "x").is_err());

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn uses_lists_the_places_that_need_a_component() {
    let uses = codemap_cli::notes::uses(
        &indexed(),
        &fixture(),
        "components/CustomTooltip.tsx",
        "CustomTooltip",
    )
    .unwrap();
    assert_eq!(uses[0]["name"], "AnalysisChart");
    assert_eq!(uses[0]["usedBy"][0]["name"], "AnalysisPage");
    assert_eq!(uses[0]["usedBy"][0]["pages"][0], "/analysis");
}
