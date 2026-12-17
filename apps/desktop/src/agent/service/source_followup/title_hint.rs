//! A title can suggest a use, but cannot establish file contents or findings.
pub(super) fn purpose(title: &str) -> &'static str {
    let words = title
        .to_ascii_lowercase()
        .replace(|c: char| !c.is_alphanumeric(), " ");
    // Ignore separators in assay names such as scRNA-seq and single‑cell.
    let compact = words.replace(' ', "");
    let has = |terms: &str| terms.split_whitespace().any(|term| compact.contains(term));
    let cell = has("singlecell scrnaseq 单细胞");
    let rna = has("transcriptom rnaseq 转录组 转录谱 单细胞rna 单核rna")
        || words
            .split_whitespace()
            .any(|s| matches!(s, "rna" | "mrna"));
    let nucleus = has("singlenucleus singlenuclei snrnaseq 单核转录 单核rna 单细胞核");
    let spatial_rna = has("spatialtranscriptom spatialrnaseq 空间转录 空间rna");
    let spatial_protein = has("spatialproteom 空间蛋白");
    let gwas = has("gwas genomewideassociation 全基因组关联");
    let code = words
        .split_whitespace()
        .any(|s| matches!(s, "code" | "scripts" | "software"))
        || has("分析代码 分析脚本 补充代码 rpackage");

    if spatial_rna && spatial_protein {
        return "可对照组织不同位置的基因表达和蛋白质分布。";
    }
    if spatial_rna && (cell || nucleus) {
        return "可把不同细胞群的基因表达与组织位置对照，研究各类细胞集中在哪些区域。";
    }
    if spatial_rna {
        return "可比较组织不同位置的基因表达，寻找在特定区域更活跃的基因。";
    }
    if spatial_protein && cell {
        return "可比较不同细胞的蛋白质水平，并观察这些差异在组织中的分布。";
    }
    if spatial_protein {
        return "可研究蛋白质在组织中的分布，比较不同区域的蛋白质水平。";
    }
    if cell && has("proteom 单细胞蛋白") {
        return "可比较单个细胞的蛋白质水平，寻找能区分细胞类型或状态的蛋白质。";
    }
    if nucleus && rna {
        return "可根据单个细胞核中的 RNA 比较不同细胞群的基因表达。";
    }
    if cell && rna {
        return "可按基因表达区分细胞群，比较不同类型或状态的细胞有哪些差异。";
    }
    if gwas && has("summarystat sumstats 汇总统计 汇总数据 摘要统计") {
        return "可查阅遗传变异与研究性状的关联强弱，关联本身不能证明因果。";
    }
    if has("genotype 基因型") {
        return "可比较样本间的遗传差异。分析这些差异与性状的关系还需配套的性状资料。";
    }
    if code && gwas {
        return "可参考全基因组关联研究的分析方法，了解如何处理或展示关联结果。";
    }
    if gwas {
        return "可了解研究者如何寻找与某种性状相关的遗传变异。";
    }
    if code {
        return "可参考研究的分析步骤，核对复现时需要的输入、参数和软件环境。";
    }
    if has("supplementarydata supplementarytable 补充数据 补充表") {
        return "可对照原文核查补充资料，具体内容需查看论文说明。";
    }
    "仅凭标题无法判断具体用途。"
}

#[cfg(test)]
mod tests {
    use super::purpose;

    #[test]
    fn distinguishes_assays_and_combined_titles() {
        for (title, expected) in [
            ("scRNA-seq atlas", "基因表达"),
            ("snRNAseq atlas", "细胞核"),
            ("Single-nucleus and spatial transcriptomics", "组织位置"),
            ("单细胞蛋白组学", "蛋白质水平"),
            ("Spatial proteomics at single-cell resolution", "不同细胞"),
            ("GWAS summary statistics", "关联强弱"),
            ("GWAS 基因型", "样本间"),
            ("Supplementary analysis code", "分析步骤"),
            ("Barcode reference", "无法判断"),
            ("Single-cell internal controls", "无法判断"),
            ("单核细胞图谱", "无法判断"),
        ] {
            assert!(purpose(title).contains(expected), "{title}");
        }
    }
}
