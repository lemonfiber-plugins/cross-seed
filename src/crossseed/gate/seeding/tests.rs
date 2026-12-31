use super::{needed, shared};

#[test]
fn a_file_stands_for_one_of_its_size_and_no_more() {
    assert_eq!(shared(vec![5, 5, 7], vec![7, 5, 1]), 12);
    assert_eq!(shared(vec![5], Vec::new()), 0);
    assert_eq!(shared(vec![3, 9], vec![4, 9, 20]), 9);
}

#[test]
fn what_one_uploader_adds_beside_the_data_leaves_it_the_same_data() {
    assert_eq!(needed(1000), 950);
    assert_eq!(needed(0), 1);
}
